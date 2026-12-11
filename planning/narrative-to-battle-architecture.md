# Seamless Narrative-to-3D-Battle Architecture

**Status:** Design blueprint (approved direction for `ALPHA-129`, `ALPHA-152`, `ALPHA-153`, `ALPHA-154`, `ALPHA-141`, `ALPHA-118`)  
**Scope:** End-to-end transition from live tabletop play (`df-table-host`, `df-playground`) into 3D tactical combat (`df-battle-host`, `df-battle-script`, `df-battlefield`, `df-battle-hand`) and back to tabletop narrative.  
**Constraints:** Full-stack Rust + server-side Lua only (no JS/TS app code; no Lua in browser), SRD 5.2.1 only (zero WotC Product Identity), zero keyword/word-list matching for gameplay decisions (closed JSON schemas validated in Rust), swappable external boundaries (`planning/coding-style.md`).

---

## 1. Exact Gap Audit: Why Current `Roll Initiative` Fails Real Play

Playtest `session=13701670` (`2026-12-11`, `ALPHA-152`, `ALPHA-153`) exposed five structural breaks between the tabletop narrative engine and the 3D battle host:

| Gap | Exact Code Today | Observed Failure in Live Play |
| :--- | :--- | :--- |
| **1. Hardcoded Arena & Generic Bandits** | `crates/df-table-host/src/seat/routes.rs` (`seat_roll_initiative`) calls `battle_session::launch_quick_battle(None, None, None)` -> `resolve_quick_battle_request` defaults to `CHURCH_LEVEL_ID` (`"34eb266d"`) and `DEFAULT_BATTLE_PRESET` (`"bandit_captain"`). Even autonomous `turn_loop.rs` (`CombatTrigger`) can only pick 2 scenes (`church`, `barn`) and 7 static presets in `assets/battle/scripts/encounter.lua`, ignoring all **330 SRD 5.2.1 monster stat blocks** already loaded by `assets/battle/data/monsters.lua`. | Tapping `Roll Initiative` in a tavern, sewer, or market alley teleports the party into the Church (`34eb266d`) fighting 4 generic Bandits instead of the actual scene NPCs/enemies (e.g., Orrin Pike and his thugs). |
| **2. Zero Pre-Claim -> 100% AI Autopilot (`ALPHA-152`)** | `battle_session::launch_battle` sends `POST /battle/launch/{level}` with `{ preset, party, hero_states }` — **no `claimed_heroes` list**. `df-battle-host/src/arena.rs` starts `paced_ticks` immediately after the opening hold; because `battle.hand.controlled` is empty, `assets/battle/scripts/hand.lua::M.hold` returns `false` and `tactics.lua` runs AI autopilot for every human hero. | Human players (`Bram Ironheart`, `Silvain`, `Adolferu Hiteru`) watch the server AI walk, shoot, and auto-roll their heroes while their phones sit showing `"Play <Hero>"` instead of `"Your turn"`. |
| **3. Hardcoded ID->Stock-Model Collisions (`ALPHA-153`)** | `assets/battle/vfx/manifest.json` maps numeric hero IDs directly to demo assets (`"hero-3": "kaelen"`, `"hero-4": "wren"`, ..., `"hero-9": "bram"`), and `assets/battle/models/manifest.json` maps those 6 art IDs to 6 rigged Tripo/Meshy `.glb` models. `df-battlefield/src/turn_order_page.rs::paint_portrait` and `vfx_stage.rs` only look up static manifest art; `df-battle-hand/src/draw.rs::header` renders only a 1-letter `bh-medallion`. | `Silvain` (`hero-3`) renders as stock male fighter Kaelen; `Bram Ironheart` (`hero-4`) renders as stock female dwarf Wren; `Adolferu Hiteru` (`hero-2`) has no mapping and falls back to a rim-lit `silhouette-biped` shadow. None of the party's Look Studio art (`ref-*.png`, `head-*.png`, `portrait-*.png`) or cached NPC portraits (`ALPHA-113`) appear anywhere in 3D battle or Phone Hand. |
| **4. Missing Tactical & Staging Continuity** | `encounter.lua::build` always places heroes at `inset = 20%` west and enemies at `80%` east. `rules/init.lua::M.begin` ALREADY supports `lighting`, `surprised`, `surprised_side`, `water`, and per-monster `hp`/`ac`, and `hand/view.rs` already distinguishes `info.player == false` allies — but `encounter.lua` never wires any of them from `battle.config`. | Room layout (`RoomBlueprint` zones, `RoomState` occupants, `PartyStaging`), SAM3 left/center/right positions, surprise, dim/dark lighting, allied/non-combatant NPCs (e.g., Nell Bracken), and non-lethal/flee stakes are discarded on transition. |
| **5. Thin Post-Battle Handoff** | `battle_session::watch_battle_until_end` syncs `HeroBattleState` (HP, temp HP, slots, exhaustion, concentration, ammo, costly materials) and appends a single plain text line (`"Battle ended (Victory!) after N rounds — ..."`) to `seats().hear(...)`. It does **not** trigger a Storyteller aftermath beat, update `WorldAtlas` NPCs/state, update `visual_condition` (`ALPHA-141`), record enemy fates (`defeated`/`subdued`/`fled`), award loot to `WorldBook`, or render a post-battle scene plate. | Returning from combat drops the TV back onto the stale pre-battle scene plate with defeated enemies still standing in the picture and no spoken Storyteller resolution until a player manually types something. |

---

## 2. Hero & NPC Visual Identity on the 3D Battlefield

### 2.1 Core Insight: `df-battlefield` Already Has a Production 3D Cutout Standee Pipeline

`crates/df-battlefield` already separates **figure presentation** cleanly from **Lua rules** and supports two rendering paths on top of the same 3D miniature base rings (`figures.rs`):

1. **Rigged 3D GLB (`model_stage.rs`):** Used ONLY when `ModelManifest::character_for_art(art)` matches a rigged `.glb`.
2. **Camera-Facing 3D Cutout Standee (`vfx_stage.rs` + `sprites.rs` + `vfx.wgsl`):** Renders alpha-cutout RGBA textures (`256x384` `Texture2DArray` with alpha-weighted mipmaps via `vfx_stage::write_layer`) standing upright on the combatant's 3D base ring, with:
   - Directional facing flip toward targets (`Facing::Left | Right | Front`),
   - Standing idle breathing bob (`BOB_SHARE`) and condition tremble (`TREMBLE_SHARE`),
   - Condition shaders (bloodied, poisoned, burning, frozen, invisible shimmer, greyscale),
   - Per-damage-family hit-flash (`flash`, `flash_family`),
   - Topple-to-floor when `Pose::Down` or `Pose::Dead` (`LYING_LIFT_M`).

**Architectural Decision:** Use a **two-tier progressive visual pipeline** behind one unified `CombatantVisual` contract:
1. **Tier 1 — Instant `$0` Cutout Standees + Authentic Portraits (`ALPHA-153`):** Ready in `< 200 ms` from existing Look Studio `ref-<hero>.png` / `head-<hero>.png` and cached NPC portraits (`ALPHA-113`). Guarantees 1:1 likeness for every hero and named NPC immediately, even if combat starts seconds after joining.
2. **Tier 2 — Async Custom Rigged 3D Hero Miniatures (`ALPHA-154`):** Triggered asynchronously at Look Studio **`Lock in`** (Stage 1: Front + Back T-pose turnaround -> Stage 2: multiview 3D mesh + pure-Rust `+X -> +Z` turn + Mixamo auto-rig). Because it runs in the background during lobby/intro/exploration (~60–180 s), every custom hero upgrades seamlessly from their cutout standee to their own animated 3D miniature with zero battle-start delay.

### 2.2 Visual Approach Comparison (Cost, Latency, Identity)

| Approach | Identity Fidelity | Cost / Character | Latency to Battle Start | Fits Current Renderer? |
| :--- | :--- | :--- | :--- | :--- |
| **Stock 3D GLBs (6 demo meshes)** | Terrible (everyone looks like Kaelen/Wren) | $0 | 0 ms | Yes (causes `ALPHA-153`) |
| **Custom Cutout Standees (`ALPHA-153`)** | **Exact 1:1 likeness** (heroes & named NPCs) | **$0** (reusing existing `ref-*.png` / `npc-portrait-*.png`) | **< 200 ms** (cached at Lock-in / NPC creation) | **Yes — native `VfxStage` + `sprites.rs`** |
| **Async Lock-In 3D Hero Mesh + Mixamo Rig (`ALPHA-154`)** | **Full 3D animated likeness** (front & back detail, Mixamo clips) | **`$0.83` supplier / `~$1.00` billed** (one-time, permanently cached on hero) | **0 ms at battle start** (runs async during lobby/exploration; instant standee fallback if still in flight) | **Yes — native `ModelStage` + `df-rig` Mixamo retargeting** |

### 2.3 Zero-Cost Asset Reuse & Cutout Generation Pipeline

Every seated hero already has three Look Studio files on disk (`crates/df-table-host/src/look/studio.rs`):
- `ref-<hero_id>.png`: Three-view head-to-feet turnaround shot on a **plain studio background** (`studio.rs:298`).
- `portrait-<hero_id>.png`: Styled character portrait.
- `head-<hero_id>.png`: Tight square head-and-shoulders headshot.

Every notable narrative NPC already gets a background cached portrait (`ALPHA-113`, `scene_plate.rs:1714`):
- `npc-portrait-<session_tag>-<npc_slug>.png`, recorded in `WorldAtlas.npc_portraits` and `PersistedSceneNpc.portrait_media`.

**Standee Cutout Strategy (No Extra Image-Gen Spend):**
1. **Heroes (at Lock-In or first battle launch, cached as `standee-<hero_id>.webp`):**
   - Crop the **front full-body panel** (left third) of `ref-<hero_id>.png` — the exact same source technique already documented in `assets/battle/vfx/manifest.json:781` (`"assets/playground/media/ref-3.png, front view, background keyed"`).
   - Remove the plain studio background through a swappable **`BackgroundKeyer` port**:
     - **Default local Rust adapter ($0, ~15 ms):** Border flood-fill chroma/luma keying with soft alpha feathering (works cleanly because Look Studio enforces a plain studio backdrop) -> resize & bottom-align feet to `256x384` RGBA WebP.
     - **Optional ML cutout adapter (swappable):** Local ONNX / RMBG / SAM3 person mask when cutting out non-plain backgrounds (e.g., an NPC cropped from a scene plate or textured portrait).
2. **Named Narrative NPCs (`standee-npc-<slug>.webp`):**
   - If `WorldAtlas.npc_portraits[slug]` exists: cut out head-and-shoulders bust onto a styled tabletop **acrylic/brass standee token frame** (with subtle faction rim), or use SAM3's existing mask from the active scene plate (`SceneLayout` region crop) when available for a full-body silhouette!
   - If no portrait exists yet (e.g., generic minions spawned mid-encounter): fall back cleanly to `SpriteManifest.kinds[srd_statblock_id]` (e.g., `bandit`, `guard`, `goblin`, `skeleton`, `zombie`, `wolf`), then `silhouettes[size]`.
3. **Never Collide Custom Heroes with Demo GLBs:**
   - Remove the hardcoded numeric `"hero-3": "kaelen"` .. `"hero-9": "bram"` overrides from `assets/battle/vfx/manifest.json` (or ignore `combatants[id]` overrides whenever a combatant carries a custom `visual.standee_url`).
   - Only bind a rigged 3D `.glb` when a character explicitly has a verified `visual.model_id` (e.g., future Tripo/Meshy async build completed for that specific hero sheet, or a predefined demo hero).

### 2.4 Wire & Renderer Contract for Dynamic Combatant Visuals

Extend `CombatantView` (`crates/df-battlefield/src/wire.rs`) and `HeroEntry` / `HeroSheet` / `OrderEntry` (`crates/df-battle-hand/src/wire.rs`) with an optional, additive `visual` block:

```rust
/// Optional per-combatant presentation override supplied by `df-table-host` on launch.
/// Never influences Lua rules; purely drives TV standees, rigged 3D models, HUD portraits,
/// and Phone Hand cards.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct CombatantVisual {
    /// Same-origin URL to a square headshot for Initiative ladder, Intro cards, and Phone Hand.
    /// e.g. `/media/head-hero-4.png` or `/media/npc-portrait-<tag>-orrin_pike.png`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub portrait_url: Option<String>,
    /// Same-origin URL to a `256x384` alpha-cutout standee for the 3D battlefield billboard.
    /// e.g. `/media/standee-hero-4.webp` (instant fallback while a 3D model loads or builds)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standee_url: Option<String>,
    /// Optional static rigged model id in `assets/battle/models/manifest.json` (demo heroes).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    /// Same-origin URL to a custom hero's Mixamo-rigged `.glb` built by `ALPHA-154`.
    /// e.g. `/media/model-hero-4-rigged.glb` (loaded dynamically by `ModelStage` with zero restart)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_url: Option<String>,
    /// Target world height in metres for `model_url` (e.g. 1.70 human, 1.30 dwarf, 1.05 halfling).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_height_m: Option<f32>,
    /// Precomputed hip height in metres from `df_rig::RigProfile` so `df-battle-host`'s
    /// `MoveHold` matches the TV's walk animation pace without re-parsing the GLB on every poll.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_hip_height_m: Option<f32>,
    /// Facing direction of the standee texture (`front` | `left` | `right`).
    #[serde(default)]
    pub faces: Option<Facing>,
    /// Optional visual condition badge/tint hint carried from narrative (`ALPHA-141`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visual_condition: Option<String>,
}
```

**How Each Surface Uses `CombatantVisual`:**
- **TV 3D Battlefield — Cutout Standee (`VfxStage`):** Add dynamic texture slots to `VfxStage`'s `Texture2DArray` (allocate `static_count + MAX_DYNAMIC_COMBATANTS` — e.g. +16 layers — at startup). When a `BattleView` arrives containing a `combatant.visual.standee_url` not yet uploaded, `df-battlefield` fetches the image asynchronously, decodes to `256x384` RGBA via browser `ImageBitmap` + `OffscreenCanvas`, writes into a free dynamic layer via existing `vfx_stage::write_layer`, and binds `combatant.id -> dynamic_layer`. Add a subtle **lunge/recoil offset** along the actor->target vector during `Melee`/`Ranged` cues so standees feel punchy and alive in 3D space!
- **TV 3D Battlefield — Dynamic Rigged 3D Model (`ModelStage`):** `crates/df-battlefield/src/model_stage.rs` ALREADY fetches `.glb` models lazily in parallel via `spawn_local`, keeping the figure on its `VfxStage` cutout standee until `Slot::Ready` uploads to the GPU (and silently staying on the standee on load failure). Add `ModelStage::want_dynamic(combatant_id, model_url, "mixamo", height_m)` so custom hero `.glb` files load straight from same-origin `/s/<sid>/media/model-hero-<id>-rigged.glb` and immediately retarget onto the already-loaded `assets/battle/models/clips/*.clip.json` animation library (`combat_idle`, `walk`, `run`, `attack`, `axe_chop`, `archery_shot`, `cast`, `hit_reaction`, `dying_backwards`).
- **TV Turn Order Ladder, Intro Cards & Pause Screen (`turn_order_page.rs`, `intro_page.rs`, `pause_page.rs`):** In `paint_portrait`, prefer `combatant.visual.portrait_url` first; only fall back to `SpriteManifest::art_for` if absent.
- **Phone Battle Hand (`df-battle-hand/src/draw.rs`):** Replace the plain letter `bh-medallion` in `header()` and `hero_list()` with the hero's real `portrait_url` (`<img>` with `object-fit: cover`, falling back to `bh-medallion` initial on error), and show miniature enemy/ally portraits on target buttons and the turn-order strip.
- **Same-Origin Security:** All portrait, standee, and `.glb` URLs are validated relative paths (`/media/...` or `/s/<sid>/media/...`) served through `df-table-host` with existing session scoping — never arbitrary external URLs, never leaking host paths.

---

### 2.5 `ALPHA-154`: Async Hero 3D Model Creation Triggered at Character Creation (`Lock in`)

Today our rigged hero workflow lives in offline dev scripts (`development/battle-model-generate.py` -> `development/battle-model-turn.py` -> `assets/battle/models/manifest.json`) and takes **~60–180 seconds** per character — far too slow to run when a player taps `Roll Initiative`, yet **perfectly timed** to run asynchronously in the background the instant a player taps **`Lock in`** in Look Studio (`crates/df-table-host/src/look/studio.rs::lock_in`). While the rest of the party finishes character creation, starts the adventure, and plays the opening narrative scenes, every hero's custom rigged 3D miniature finishes building automatically in the background!

#### End-to-End Pipeline (`LookStudio::lock_in` -> Rigged `.glb`)

```text
Player taps "Lock in" in Look Studio (studio.rs::lock_in)
  │
  ├── [Sync / fast path — unchanged]
  │     Lock hero in Book::Heroes -> generate ref-<id>.png -> LockState::Locked (player unblocked!)
  │     Background pack (run_parallel_items): head-<id>.png, portrait-<id>.png, ready-<id>.png
  │     Instant $0 standee: StudioBackdropKeyer(ref-<id>.png) -> standee-hero-<id>.webp (< 200 ms)
  │
  └── [Async Stage 1 — T-Pose Turnaround, ~12–20 s]
        1a. tpose-front-<id>.png (1024x1536, 2:3) — conditioned on ref-<id>.png + head-<id>.png
        1b. tpose-back-<id>.png  (1024x1536, 2:3) — conditioned on ref-<id>.png + tpose-front-<id>.png
              │
              v
      [Async Stage 2 — Multiview 3D Mesh + Turn + Auto-Rig, ~60–150 s]
        2a. BattleModelPort::generate_mesh(tpose_front, tpose_back)
              -> fal.ai Tripo multiview image-to-3d (fallback: tripo3d/h3.5/image-to-3d single-view)
        2b. Pure-Rust GLB rotation: df_rig::turn_glb_y(&raw_glb, -90.0)  (+X -> +Z, < 5 ms, $0)
        2c. BattleModelPort::rig_character(turned_glb, skeleton="mixamo", height_m)
              -> fal-ai/meshy/rigging (NO per-character clips needed; reuses shared Mixamo clips!)
        2d. Server-side validation: df_rig::RiggedModel::from_glb + RigProfile::new("mixamo")
              -> computes exact hip_height_m -> writes model-hero-<id>-rigged.glb + sidecar meta
              -> updates HeroPack.model_3d = PackStatus::Ready("model-hero-<id>-rigged.glb")
```

#### Stage 1: Front + Back T-Pose Turnaround Generation

- **Format Decision — Two Separate `2:3` Renders (`tpose-front-<hero>.png` + `tpose-back-<hero>.png`), NOT a Single Split Sheet:**
  - In a single side-by-side split sheet, outstretched 90° T-pose arms frequently collide across the center seam or clip at the frame edges, breaking automatic cropping and causing Tripo to fuse hands or truncate sleeves.
  - Generating **two dedicated `1024x1536` (`2:3`) studio renders** gives full horizontal margin for the complete outstretched T-pose wingspan with zero crop heuristics, and passes directly into multiview 3D APIs (`front_image_url`, `back_image_url`) cleanly.
- **Prompt & Conditioning Spec (Named `const` in `crates/df-table-host/src/look/studio.rs`):**
  - **`tpose-front-<hero>.png`** (conditioned on locked `ref-<hero>.png` + `head-<hero>.png`):
    - *"Full-body orthographic front view of this exact character standing straight in a strict symmetrical T-pose: both arms extended straight out horizontally at 90 degrees to the torso with palms down and fingers relaxed, legs straight and slightly apart, feet flat on the ground, facing straight forward at eye level. Identical face, hair, species proportions, armor, clothing, belt, and colors from the reference sheet. No handheld weapons, staffs, shields in hands, or floating props. Plain flat neutral mid-grey studio background, even shadowless studio lighting, full head-to-feet margin inside frame."*
  - **`tpose-back-<hero>.png`** (conditioned on `ref-<hero>.png` + `tpose-front-<hero>.png`):
    - *"Full-body orthographic direct rear back view (180 degrees from behind) of this exact character in the exact same symmetrical T-pose, matching the silhouette height, shoulder line, arm span, waistline, and foot stance of the front T-pose image pixel-for-pixel. Show authentic rear details matching the character's design: back of hair, cloak/cape drape, collar, backpack/quiver/scabbard strapped neatly to the back, rear armor plates, and boots. No weapons held in hands. Plain flat neutral mid-grey studio background, even shadowless studio lighting."*
  - **Why no handheld weapons in the T-pose:** Meshy's Mixamo auto-rigger skins held weapons onto forearm/finger bones, causing grotesque bending during `walk`, `cast`, and `hit_reaction`. Clean unarmed hands rig reliably on the first try; weapons can attach cleanly to `BodyAnchors` hand sockets later.

#### Stage 2: Async Multiview 3D Mesh + Pure-Rust `+X -> +Z` Turn + Mixamo Auto-Rig

1. **Swappable Port (`crates/df-table-host/src/look/model_3d.rs`):**
   - Define `trait BattleModelPort: Send + Sync` with two async methods:
     - `generate_mesh(front_png, back_png: Option<&[u8]>, quality) -> Result<MeshOutput, BattleModelError>`
     - `rig_character(turned_glb: &[u8], height_m: f32) -> Result<RigOutput, BattleModelError>`
   - **Production Adapter (`FalBattleModelAdapter`):**
     - Uses `DF_FAL_KEY` / `FAL_KEY` via `https://queue.fal.run/` (identical queue/poll/response pattern as `development/battle-model-generate.py` and `crates/df-battle-host/src/finisher/fal.rs`, with hard bounded timeout `600 s` and **never retries a failed paid call**).
     - **Mesh:** Calls Tripo multiview image-to-3d with `front_image_url` (`tpose-front`) + `back_image_url` (`tpose-back`) and `MESH_INPUT` (`texture: true`, `pbr: true`, `texture_quality: "standard"`, `geometry_quality: "detailed"`, `face_limit: 60000`). If `tpose-back` failed or multiview is disabled via config, falls back cleanly to single-view `tripo3d/h3.5/image-to-3d` using `tpose-front`.
     - **Turn (`+X -> +Z`) in Pure Rust (`crates/df-rig/src/glb.rs`):** Add `pub fn turn_glb_y(glb: &[u8], degrees: f32) -> Result<Vec<u8>, RigError>`, porting the exact 50-line logic of `development/battle-model-turn.py` (rotates tightly packed float32 VEC3 `POSITION` and `NORMAL` accessors by `-90°` around `+Y`, updates `min`/`max` bounds, repacks GLB header + JSON + BIN chunks in `< 5 ms`, zero Python dependency in production containers!).
     - **Auto-Rig:** Calls `fal-ai/meshy/rigging` with `skeleton_template: "mixamo"` and species-matched `height_meters` (derived from `BodyFrame` / species table: Small `1.05`, Dwarf `1.30`, Medium `1.70`, Tall `1.95`), with **`enable_animation: false`** (saves `$0.12`/clip because `assets/battle/models/clips/*.clip.json` ALREADY contains every standard combat animation clip shared across all Mixamo rigs via `df_rig::RigProfile::pose_locals`!).
     - **Server-Side Rig Verification:** Before saving, run `RiggedModel::from_glb(&rigged_glb)` and `RigProfile::new(&model.rig, &mixamo_convention)` + `hip_height_m(...)`. Persist `model-hero-<id>-rigged.glb` plus a tiny JSON sidecar (`{ "height_m": 1.70, "hip_height_m": 0.94, "matched_bones": 22, "source_lock_hash": "..." }`) in the hero's media directory. If validation fails, mark `PackStatus::Failed` and keep the cutout standee safely.
   - **Faithful Fake Adapter (`FakeBattleModelAdapter`):** Used in unit/integration tests to verify queuing, spend reservation, cancellation, and dynamic GLB handoff with zero network calls.

#### Exact Metered Cost & `SPEND` Accounting (Zero Unmetered fal.ai Calls)

Extend `ModelKind` (`crates/df-commerce/src/margin.rs`) with `ModelKind::Model3d` (`"model_3d"`), billed through the single canonical `app.spend()` ledger (20% default margin / live session margin bps, pre-quoted & reserved before each outbound call):

| Pipeline Step | Provider / Endpoint | `ModelKind` | Supplier Cost | Billed @ 20% Margin | Notes |
| :--- | :--- | :--- | ---: | ---: | :--- |
| **1a. Front T-Pose** (`tpose-front-<id>.png`) | Configured Image backend | `Image` | `$0.04` (`40,000` µUSD) | `$0.048` | Runs once on `Lock in` |
| **1b. Back T-Pose** (`tpose-back-<id>.png`) | Configured Image backend | `Image` | `$0.04` (`40,000` µUSD) | `$0.048` | Conditioned on front T-pose |
| **2a. 3D Mesh** (Tripo multiview / `h3.5`) | `fal.ai` Tripo (`detailed`, 60k tris, PBR) | `Model3d` | `$0.55` (`550,000` µUSD) | `$0.660` | Standard `$0.40` + detailed `$0.15` (dated 2026-12-08) |
| **2b. +X -> +Z Bake** (`df_rig::turn_glb_y`) | Local pure Rust (`df-rig`) | — | `$0.00` | `$0.000` | `< 5 ms`, zero external call |
| **2c. Mixamo Auto-Rig** (`fal-ai/meshy/rigging`) | `fal.ai` Meshy (`mixamo`, no clips) | `Model3d` | `$0.20` (`200,000` µUSD) | `$0.240` | Reuses shared `clips/*.clip.json` (`$0` clips) |
| **Total per Custom Hero (one-time, cached forever)** | | | **`$0.83`** (`830,000` µUSD) | **`$0.996`** (~`$1.00`) | Amortized across the entire campaign! |

- **Session Pool & Config Guardrails:**
  - Controlled by `DF_BATTLE_3D_MODELS_ENABLED` (default `true` when `DF_FAL_KEY`/`FAL_KEY` is configured; cleanly `false` in offline/fake dev setups) and optional per-session toggle (`Host Controls -> 3D Hero Miniatures`).
  - Pre-quote each stage via `app.spend().reserve(...)` before dispatching to `fal.ai`. If the session compute pool lacks funds (`SpendRefusal::InsufficientPool`) in commercial mode, **never block hero Lock-in or gameplay** — record `LOOK model_3d_skipped reason=insufficient_pool` and seamlessly use the `$0` cutout standee (`ALPHA-153`).
  - In `Profile::Development` (`enforced == false`), spend is still logged and metered in `SPEND` audit lines without blocking local play.
  - **AI Companions (`ALPHA-118`):** Companion starter archetypes reuse pre-bundled static rigged `.glb`s from `assets/battle/models/` (`$0` extra spend per session!).

#### Deduplication, Cancellation & Re-Edit Rules

Reuse `LookStudio`'s existing atomic claim & cancellation machinery (`crates/df-table-host/src/look/studio.rs`):
1. Extend `PackItem` with `TposeFront`, `TposeBack`, and `Model3d` (`HeroPack` persists `PackStatus::Unmade | Pending | Ready(file) | Failed` in `Book::Heroes`).
2. **Claim-once guarantee:** `open.books().claim_pack(hero, ...)` transitions `Unmade -> Pending` atomically before spawning. A hero that already has `Ready("model-hero-<id>-rigged.glb")` matching its locked `ref-<id>.png` hash is **never** regenerated across sessions, reconnects, or container restarts.
3. **Re-edit cancellation:** If a player hits `"Try again"` / re-edits in Look Studio (`LookStudio::again` -> `cancel_seat_pack(app, seat, None)`), any in-flight Stage 1 T-pose task is aborted immediately before Stage 2 ever starts. Because Stage 2 only fires *after* `Lock in` commits `Book::Heroes`, pre-lock edits never waste a single `$0.75` fal.ai 3D call!
4. **Live Upgrade During Active Play:**
   - **Combat starts BEFORE `.glb` finishes:** `battle_session::launch_battle` sees `model_3d == Pending`, sets `visual.standee_url = Some("/media/standee-hero-<id>.webp")` and `visual.model_url = None`. Combat starts instantly with zero waiting on the hero's exact cutout standee!
   - **Combat starts AFTER `.glb` finishes:** `launch_battle` populates BOTH `visual.standee_url` (instant placeholder while browser downloads the `.glb`) AND `visual.model_url = Some("/media/model-hero-<id>-rigged.glb")` + `model_height_m` + `model_hip_height_m`. `ModelStage` streams the `.glb` in the background (~300 ms on LAN) and swaps the figure smoothly from standee to animated 3D miniature — and if `.glb` finishes *mid-battle*, `df-table-host` can push a `POST /battle/visuals/{level}` update so the hero upgrades live on the next `BattleView` tick without interrupting turns!

---

## 3. Narrative-to-Encounter Translation Contract (Zero Keyword Matching)

Per owner decision (`2026-11-07`), **no code may ever parse prose or match keywords** to guess enemies, arenas, or surprise. Every combat transition — whether triggered autonomously by the Storyteller OR initiated by a player tapping **`Roll Initiative`** — passes through a single closed-schema model contract (`EncounterSpec`) validated strictly in Rust against canonical IDs and enums.

### 3.1 Dual Entry Paths Converging on One Encounter Builder

```text
Path A: Storyteller Turn Escalation            Path B: Player Taps "Roll Initiative" (Phone Roll Tab)
(turn_loop.rs emits combat_trigger)            (POST /play/seat/battle/initiative)
                \                                                /
                 v                                              v
        [If combat_trigger already carries          [Fast 1-shot Jev / Storyteller call:
         full EncounterSpec -> use directly]         `judge_encounter_spec` (~2-4s, low tokens)
                 \                                   fed: current PlaceNode + RoomBlueprint +
                  \                                  RoomState + scene_npcs + SAM3 layout +
                   \                                 recent 6 transcript turns + party level]
                    \                                           /
                     +--------------------+--------------------+
                                          v
                     Rust Validator (`encounter_bridge::validate`)
                     - Every `srd_statblock_id` verified against live 330-entry SRD catalog
                     - CR/count clamped to fair party-level difficulty band (unless boss flag)
                     - `source_npc_id` resolved to cached `portrait_media` & `visual_condition`
                     - `setting_archetype` mapped to best Arena catalog entry + lighting/grade
                     - `party_placement` & `enemies[].starting_zone` converted to grid anchors
                                          v
                     POST /battle/launch/{resolved_level}
                     { encounter: DynamicEncounterPayload, party, hero_states,
                       claimed_heroes, visuals, atmosphere }
```

**UX While `Roll Initiative` Resolves (Path B):**
- Immediately show an optimistic `"Rolling Initiative..."` status on the tapping phone and a brief `"Steel flashes — staging the battlefield..."` banner on TV (`SceneChange::Banner`), while `judge_encounter_spec` runs with a hard **8-second timeout** (`TEXT_DEADLINE` subset).
- **Fail-safe fallback (zero wedge):** If the model call times out or the compute pool is empty, fall back deterministically using structured state already in memory (never prose keywords): `PlaceNode.kind` (`Tavern | Market | Street | Dungeon | Wilds | ...`) -> default `SettingArchetype` + current `RoomState.occupants` mapped by a safe default SRD statblock (`tough` / `bandit` / `guard` scaled to party level).

### 3.2 Closed JSON Schema: `EncounterSpec`

Registered with OpenAI Responses `strict: true` (`additionalProperties: false` on every object). Replaces the narrow 7-preset `CombatTrigger` in `turn_loop.rs`:

```json
{
  "title": "Brawl at the Broken Lantern",
  "setting_archetype": "tavern_interior",
  "lighting": "dim",
  "surprise": "none",
  "stakes": "subdue_or_drive_off",
  "opening_narration": "Orrin Pike kicks back his stool and draws a wicked shortsword as two hired bruisers block the taproom door.",
  "party_placement": {
    "formation": "threshold_entry",
    "anchor_zone": "west"
  },
  "enemies": [
    {
      "name": "Orrin Pike",
      "source_npc_name": "Orrin Pike",
      "srd_statblock_id": "bandit_captain",
      "count": 1,
      "role": "boss",
      "disposition": "hostile",
      "starting_zone": "midground_center",
      "hp_scale_percent": 100,
      "visual_condition": "ale-stained coat, dagger already drawn"
    },
    {
      "name": "Pike's Bruiser",
      "source_npc_name": null,
      "srd_statblock_id": "tough",
      "count": 2,
      "role": "bruiser",
      "disposition": "hostile",
      "starting_zone": "frontline",
      "hp_scale_percent": 100,
      "visual_condition": null
    }
  ],
  "allies": [
    {
      "name": "Nell Bracken",
      "source_npc_name": "Nell Bracken",
      "srd_statblock_id": "commoner",
      "role": "non_combatant",
      "starting_zone": "backline_cover",
      "visual_condition": "drenched in sewer grime"
    }
  ],
  "environment_cues": {
    "cover_density": "medium",
    "hazards": ["slippery_floor"],
    "music_intensity": "skirmish"
  }
}
```

**Closed Enums Validated in Rust:**
- `setting_archetype`: `tavern_interior | market_alley | sewer_undercroft | stone_bridge | chapel_ruin | barn_courtyard | forest_road | guild_office | dockside_warehouse | dungeon_vault | crypt_chamber | town_square`
- `lighting`: `bright | dim | darkness | sunlight` (matches `assets/battle/rules/init.lua:26` verbatim!)
- `surprise`: `none | party_surprised | enemies_surprised` (maps directly to `encounter.surprised_side` in `rules/init.lua:140`!)
- `stakes`: `defeat_foes | subdue_or_drive_off | survive_and_escape | protect_ally`
- `role`: `bruiser | skirmisher | ranged | caster | boss | minion | support | non_combatant`
- `starting_zone`: `frontline | flank_north | flank_south | midground_center | backline | backline_cover | ambush_behind`
- `party_placement.formation`: `threshold_entry | clustered_center | line_abreast | surrounded | elevated_high_ground`
- `srd_statblock_id`: Validated against a curated **party-tier-appropriate subset** of the 330 SRD 5.2.1 monster IDs in `assets/battle/data/monsters/cr_*.lua` (passed dynamically in the prompt facts filtered to `CR <= party_avg_level + 3` so the model never accidentally spawns a CR 21 Lich against Level 1 heroes, and never emits an unknown ID).

### 3.3 Dynamic Roster Instantiation in `df-battle-host` & `encounter.lua`

Instead of forcing every fight through the 13 static `PRESETS` in `assets/battle/scripts/encounter.lua`:

1. Extend `BattleConfig` (`crates/df-battle-script/src/runtime.rs`) with `encounter: Option<serde_json::Value>`, written into the ECS resource `battle.encounter` alongside `battle.config` and `battle.party` (and recorded in `ReplaySource` so deterministic replays work identically!).
2. Update `assets/battle/scripts/encounter.lua::build()`:
   - **If `battle.encounter` is present:**
     - Instantiate every entry in `battle.encounter.enemies` (`{ id, name, kind = srd_statblock_id, hp, ac, col, row }`) and `battle.encounter.allies` (spawned on `side = "heroes"` with `player = false` — `hand/view.rs:63` ALREADY excludes `player == false` from claimable human heroes, and `tactics.lua` runs defensive/cover tactics for `non_combatant` or support tactics for allied fighters!).
     - Place heroes, allies, and enemies using zone-aware square selection (`pick_zone_squares(zone, formation)`) on the level's real voxel `FloorGrid`, honoring narrative staging (e.g., SAM3 `left/center/right` or `RoomState.occupants[].zone_id` mapped to `ScreenPosition` -> grid quadrants) while guaranteeing open, reachable floor squares on the same elevation where possible.
     - Pass `lighting`, `surprised_side`, and optional `water` / `difficult_terrain` squares directly into `rules.begin(encounter)` (which ALREADY implements them!).
   - **If `battle.encounter` is absent:** Preserve exact backwards compatibility with `battle.config.preset` and `PRESETS` for dev tests and gauntlets.
3. **Subdue / Escape Stakes (`outcome.lua`):**
   - Add an optional `battle.stakes` ECS resource (`defeat_foes | subdue_or_drive_off | survive_and_escape`).
   - Under `subdue_or_drive_off`, melee takedowns can default to non-lethal knockout (`unconscious` + `stable`, SRD 5.2.1 "Knocking a Creature Out") and demoralized foes below 25% HP after their boss falls can yield/flee cleanly rather than fighting to the last goblin.
   - Add a host- or phone-triggered **`Retreat / Parley`** escape hatch when `stakes == survive_and_escape` or all standing heroes reach the entry threshold zone.

---

## 4. Arena & Environment Pipeline (Solving the "Always a Church" Problem)

Today `df-battle-host` loads CounterSplat Gaussian-splat levels from `catalog.json` + `assets/battle/scenes/*.json`, and only **three** scene manifests exist (`church.json` `34eb266d`, `barn.json` `58d333ae`, `ghost-town.json` `fb3b5ed5`).

### 4.1 Phase 1–2 (Immediate & Short-Term): Archetype Arena Catalog + Dynamic Atmosphere

1. **Expose All Available Arenas via `ArenaCatalog`:**
   - Add metadata tags to each `assets/battle/scenes/<scene>.json` under `resources.battle`:
     ```json
     "archetypes": ["barn_courtyard", "tavern_interior", "dockside_warehouse"],
     "tags": ["timber", "indoor", "rustic"],
     "default_ambience": "barn_rain"
     ```
   - `df-table-host` queries `GET /battle/levels.json` (extended with optional `archetypes` & `scene_id`) and resolves `EncounterSpec.setting_archetype` via deterministic table lookup (never prose matching):
     - Timber/indoor (`tavern_interior`, `barn_courtyard`, `guild_office`, `dockside_warehouse`) -> `barn` (`58d333ae`) initially, then dedicated `tavern` / `warehouse` splats as added.
     - Stone/sacred/ruin (`chapel_ruin`, `crypt_chamber`, `dungeon_vault`, `sewer_undercroft`) -> `church` (`34eb266d`) initially, then `sewer` / `crypt` splats.
     - Outdoor street/square/road (`market_alley`, `town_square`, `forest_road`, `stone_bridge`) -> `ghost_town` (`fb3b5ed5`) when bundled in the container image, else `church` / `barn`.
2. **Dynamic Lighting & Atmosphere Overrides (`SceneView` Override on Launch):**
   - `df-battlefield`'s post-processing pipeline (`post.rs`, `scene.rs`) ALREADY supports runtime `GradeSettings` (exposure, temperature, contrast, saturation, shadows/highlights) and `PatinaSettings` (dust, god-rays, vignette, edge tint), plus `AudioMix` and `ambience`!
   - Pass an optional `atmosphere_override` on `POST /battle/launch/{level}` derived purely from `EncounterSpec.lighting` + `setting_archetype`:
     - `sewer_undercroft` + `dim`: cooler temperature (`-14`), lower exposure (`-0.35 EV`), damp green-teal shadow split, rain/drip ambience.
     - `tavern_interior` + `dim`: warm hearth temperature (`+12`), amber highlight split, warm vignette, no sun rays (`rays: 0.0`).
     - `chapel_ruin` + `sunlight`: crisp daylight + volumetric dust rays (`rays: 0.55`).
   - This makes even 3–6 core 3D splat arenas feel immediately distinct and true to the narrative lighting at **$0** cost and **0 ms** latency.
3. **Expand Curated Splat Library (6–8 Core Archetypes):**
   - Add 4–5 lightweight `single_sog` / `streamed_sog` arenas covering the highest-frequency TTRPG settings: **Tavern Taproom**, **Cobblestone Market Alley**, **Stone Sewer Undercroft**, **Forest Road / Bridge**, and **Dungeon Vault** — each with pre-baked `scene.voxel.bin`, `grid`, and `PropSlot` cover geometry.

### 4.2 Phase 3 (Mid-Term): Scene-Plate-to-Battlefield Generation (True 1:1 Setting Continuity)

Evaluate two concrete paths behind a swappable **`ArenaSource` port** (so `df-battlefield` never cares where the battlefield came from):

| Option | How It Works | Latency | Cost / Battle | Tactical Quality | Recommendation |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **A. 2.5D Top-Down Tactical Map Projection from Narrative Plate** | One image-to-image call (using the active narrative scene plate + `RoomBlueprint` zones as reference) generates an orthographic/isometric top-down battlemap (`1536x1024`) + lightweight depth/obstacle mask -> rendered as a textured 3D tabletop board plane in `df-battlefield` with the exact same 3D miniature bases, cutout standees, VFX, Jolt dice, and camera tilt-shift! | **~6–10 s** (cached on `PlaceNode.cached_battlemap` for revisits!) | **~$0.04** (one image call, cached per room) | **Very High** — 100% visual match to the exact tavern/sewer/alley the party was just standing in, zero splat artifacts, crisp 5-ft grid! | **Recommended Phase 2.5 / 3A** for bespoke rooms without a matching 3D splat! |
| **B. On-Demand 3D Gaussian Splat (World Labs Marble / Splat API)** | Send active scene plate -> generate 3D `.spz`/SOG splat + voxel floor extraction -> mount in `LevelCatalog`. | **30–90 s** (too slow for synchronous `Roll Initiative`, viable for pre-warming known dungeon boss rooms!) | **~$0.20–$0.80** | High when floor extraction succeeds; requires roof cutaway tuning | **Phase 3B** — pre-warm asynchronously when players enter a major boss `Site`/`Dungeon` node, cached per `PlaceNode.battle_level`. |

**Key Architectural Win:** Because `df-battlefield` already renders figures, bases, grid glow, VFX, and Jolt dice over a `GridView` with `GridSource::Voxels | GridSource::Flat`, adding `LevelFormat::ProjectedBoard` (a single `1536x1024` top-down battlemap texture + obstacle grid) plugs into the **exact same** `df-battle-script` Lua rules, `df-battle-hand` phone client, and `df-battlefield` WebGPU stage!

---

## 5. Human-First Combat Loop & Interactive Rolling

### 5.1 Step-0 Atomic Pre-Claim (`ALPHA-152`)

1. **Extend `POST /battle/launch/{level}` (`df-battle-host/src/routes.rs`):**
   - Accept `claimed_heroes: Option<Vec<String>>` in `ResetBody` alongside `preset`, `party`, `hero_states`, `encounter`, and `visuals`.
   - In `BattleHost::launch_with_preset_and_states` -> `Arena::start_notifying_with_states`, write `battle.hand.controlled[hero_id] = true` for every ID in `claimed_heroes` **before step 0 is recorded in `Timeline::begin` and before `paced_ticks` spawns**.
   - Also keep `battle_session.rs` fallback: if talking to an older host that ignored `claimed_heroes`, issue `POST /battle/hand/{level}/claim` for every mapped human seat immediately after launch.
2. **Seat Controller Distinction (`ALPHA-118` Ready):**
   - **Human Seats (`Holder::Guest | Holder::Friend`):** Included in BOTH `seat_actors` AND `claimed_heroes`. The battle **always pauses** (`hand.hold` -> `waiting`) on their turns, reactions, and rolls. No timeout default (owner rule `2026-12-08`). A player can explicitly tap `"Let table play"` (`DO_RELEASE`) if they step away, and reclaim at any time (`DO_CLAIM`).
   - **AI Party Companions (`Holder::AiCompanion`, `planning/ai-party-companions.md`):** Included in `party` and `hero_states`, **excluded** from `seat_actors` and `claimed_heroes`. They automatically execute `tactics.lua` + `battle.stances` on their turns while wearing their own Look Studio standees and portraits.
   - **Allied Narrative NPCs (`EncounterSpec.allies`):** Spawned on `side = "heroes"` with `player = false`; never claimable by phones; controlled by `tactics.lua` (`non_combatant` seeks total cover / Dodge / Disengage; allied fighters support heroes).
   - **Enemies (`EncounterSpec.enemies`):** Spawned on `side = "enemies"`; controlled by `tactics.lua` + `monster_actions.lua`.

### 5.2 Fixing "Strange / Auto-Rolling" UX: True Interactive Rolls on Phones

Today `df-battle-script` ALREADY has an impressive rollback-and-wait mechanism (`battle.rs::held_tick` + `host_api.rs::phone_must_roll`): whenever Lua calls `host.request_draw(kind, who, spec)` for a controlled hero, the runtime restores its pre-tick checkpoint, publishes `battle.hand.draw_waiting`, and waits for the player's phone to tap **`Roll 1d20`** (`POST /battle/hand/{level}/roll`) before re-running the tick with the exact seeded dice and throwing Jolt 3D dice on the TV.

**Two remaining UX bugs to fix:**

1. **Bug A (Immediate — `ALPHA-152`):** Because human heroes were never pre-claimed, `plays_a_hero(hand)` returned `false` in `battle.rs:159`, bypassing `held_tick()` completely so every attack, save, and damage roll auto-fired! Pre-claiming in Step 0 immediately fixes **all in-combat rolls** (attacks, damage, saving throws, ability checks, death saves).
2. **Bug B (Phase 2 — Interactive Initiative Rolls):** Even with Step-0 pre-claim, `Battle::ensure_started()` calls `self.engine.start()` directly outside `held_tick()`, so `rules/initiative.lua::M.roll()` still auto-rolls Initiative synchronously at battle creation before phones even connect!
   - **Phase 1 UX clarity:** During the battle opening, show a crisp **"Initiative Rolled"** card on phones with each hero's exact breakdown (`d20 + DEX = total`) so it feels intentional rather than mysterious, while immediately holding the first human hero's turn and every combat roll.
   - **Phase 2 True Interactive Initiative:** Split `rules.begin(encounter)` into two phases:
     - `phase = "initiative"`: Combatants spawn on the 3D board, TV frames the standoff, and every claimed human hero's phone immediately displays a big **`Roll Initiative (1d20 + DEX)`** button (parallel multi-player roll — no waiting sequentially!). As each player taps Roll, their Jolt d20 tumbles onto the TV in real time. Once all claimed human heroes have rolled (or host taps `"Roll remaining"`), enemy/companion initiatives roll, the turn ladder assembles, and `phase` transitions to `"running"`.

### 5.3 Seamless TV & Phone Transition Choreography

1. **TV (`df-playground` -> `df-battlefield`):**
   - `SceneChange::ActiveBattle` fades smoothly over the narrative plate into the same-origin `/s/<sid>/battle?level=<id>&embedded=1` WebGPU canvas (zero full-page reload; audio crossfades via Tempo -> BattleMusic).
   - Opening banner uses `EncounterSpec.title` (e.g., *"Brawl at the Broken Lantern"*) instead of `"The Church"`.
   - First-turn highlight zooms the tactical camera onto the active combatant with a clear `"Waiting on <HeroName> (Seat N)..."` pill when a human phone is deciding.
2. **Phones (`df-playground` -> `df-battle-hand`):**
   - `SeatView.active_battle` switches automatically to `/s/<sid>/hand?level=<id>&hero=<hero_id>&embedded=1` (already wired in `df-playground/src/scene_apply.rs:561`).
   - Because `<hero_id>` is pre-claimed at step 0, the player **never** sees `"The table plays <Hero> for now. [Play <Hero>]"`. Instead they land directly on their hero's sheet with their Look Studio portrait, HP/AC/slots, and either:
     - **"Your turn"** (highlighted banner + haptic/pulse cue + interactive movement grid + grouped Attack/Cast/Bonus/Action buttons), OR
     - **"<ActiveName> is acting"** (live turn order with portraits + recent feed + `"Your phone lights up when it is your move"`).
   - Add a compact `"Return to tabletop"` (Host-only abort/end button) and `"Tabletop peek"` (quick drawer showing Story leads/notes without leaving battle) in Phase 2.

---

## 6. Post-Battle Return to Narrative (`BattleAftermath`)

When `battle.state.phase == "ended"`, `watch_battle_until_end` (`crates/df-table-host/src/battle_session.rs`) must perform a complete, structured handback rather than dropping a bare text string:

### 6.1 `BattleAftermath` Contract

Extend `GET /battle/hero-states/{level}` (or add `GET /battle/aftermath/{level}` on `df-battle-host` behind the existing `*host` grant) to return:

```rust
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BattleAftermath {
    pub level: String,
    pub title: String,
    pub encounter_id: Option<String>,
    pub outcome: BattleOutcomeKind,       // Victory | Defeat | Retreat | Parley | Draw
    pub reason: String,                   // enemies_defeated | enemies_subdued | heroes_defeated | ...
    pub rounds: u32,
    pub hero_states: Vec<HeroBattleState>,
    pub hero_outcomes: Vec<CombatantAftermath>,
    pub enemy_outcomes: Vec<CombatantAftermath>,
    pub ally_outcomes: Vec<CombatantAftermath>,
    /// Compact 3-5 factual highlight bullets derived directly from feed events
    /// (e.g. "Bram Ironheart felled Orrin Pike with a critical Warhammer strike in Round 3").
    pub key_moments: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CombatantAftermath {
    pub id: String,
    pub name: String,
    pub source_npc_name: Option<String>,
    pub srd_statblock_id: Option<String>,
    pub hp: i64,
    pub max_hp: i64,
    pub status: CombatantFinalStatus,     // Standing | Bloodied | Subdued | Dying | Dead | Fled
    pub conditions: Vec<String>,
}
```

### 6.2 Five-Step Tabletop Reconciliation on Battle End

1. **Mechanical State Sync (Existing + Extended):**
   - Apply `HeroBattleState` deltas (HP, temp HP, spell/Pact slots, exhaustion, concentration, ammo, consumed materials) via `sync_battle_results_to_tabletop`.
   - Persist downed/death-save/condition consequences cleanly so a hero ending at 0 HP or Poisoned stays in that state on their tabletop sheet.
2. **Visual Condition Sync (`ALPHA-141`):**
   - For any hero or surviving ally finishing `Bloodied` (`<= 50% HP`) or having taken heavy elemental damage (`fire` -> soot-scorched, `acid`/`poison`, `dying` -> battered/bleeding), update their persisted `visual_condition` in session state so the very next tabletop scene plate visually shows the toll of the fight!
3. **WorldAtlas & Room State Mutation:**
   - Remove `Dead` / `Fled` enemies from `RoomState.occupants` (or mark `Subdued` enemies as `"bound / incapacitated on the floor"` in `occupants`).
   - Append a factual `state_changes` entry to the current `PlaceNode`'s `RoomState` (e.g. `"aftermath of Brawl at the Broken Lantern: overturned tables, broken glass, 2 thugs down"`), mark `cached_plate.dirty = true`, and mark the place `Cleared` when appropriate.
4. **Loot & Rewards into `WorldBook`:**
   - Feed `BattleAftermath` (including defeated enemies' SRD statblocks and `source_npc_name`) into an automatic **Post-Battle Storyteller Resolution Turn** (synthesized internal inbox event `InboxEntry::SystemBattleAftermath(BattleAftermath)` consumed by `turn_loop.rs`!).
   - The Storyteller narrates the immediate aftermath in 2–4 vivid voiced sentences, resolves any surrendered/captured NPCs (e.g., Orrin Pike coughing on the floorboards ready for interrogation!), awards grounded loot/clues via structured turn deltas into `WorldBook` / `story_leads`, and offers 3 fresh post-battle `suggested_actions` (e.g., *"Search Orrin's coat"*, *"Question the captured bruiser"*, *"Tend to Bram's wounds"*).
5. **Immediate Fresh Post-Battle Scene Plate:**
   - Because `cached_plate.dirty = true` and the post-battle turn sets `render_scene_plate = true` (bypassing the 1-turn cooldown for combat aftermath), TV immediately transitions from the closing 3D battle overlay to a fresh post-battle scene plate showing the battered heroes, subdued prisoners, and battle-scarred room!

---

## 7. Swappable Boundaries & `built-interfaces.md` Plan

Following `planning/coding-style.md` ("Swappable boundaries") and `AGENTS.md`:

| Concern | Owning Crate | Port / Contract | Default Adapter | Future Swappable Adapter |
| :--- | :--- | :--- | :--- | :--- |
| **Standee Cutout Generation** | `df-table-host` | `trait CutoutKeyer` (`cut_standee(src_png) -> WebP 256x384`) | `StudioBackdropKeyer` (local Rust border flood-fill, `$0`, ~15 ms) | `Sam3MaskKeyer` / ONNX RMBG adapter for complex backgrounds |
| **Async 3D Hero Mesh & Rig (`ALPHA-154`)** | `df-table-host` + `df-rig` | `trait BattleModelPort` (`generate_mesh`, `rig_character`) + `df_rig::turn_glb_y` | `FalBattleModelAdapter` (Tripo multiview/`h3.5` + `fal-ai/meshy/rigging` `mixamo`, metered via `app.spend()`) | `FakeBattleModelAdapter` (tests), self-hosted open-license mesh/rig adapter |
| **Encounter Planning** | `df-table-host` | `EncounterPlanner::plan(context) -> EncounterSpec` | `TextRuntime` closed-schema Jev/Storyteller call (`judge_encounter_spec`) | Deterministic test fake (`StaticEncounterPlanner`) & authored adventure encounters |
| **Battlefield Environment** | `df-battle-host` / `df-battlefield` | `LevelFormat` enum (`SingleSog`, `StreamedSog`, Phase 3 `ProjectedBoard`) + `ArenaCatalog` | Bundled CounterSplat SOG levels + dynamic post-grade atmosphere | On-demand 2.5D projected battlemaps or World Labs splats |
| **3D Figure Rendering** | `df-battlefield` | `CombatantVisual` (`portrait_url`, `standee_url`, `model_url`, `model_id`) | `VfxStage` dynamic 3D billboard standee + base ring (instant fallback) | `ModelStage::want_dynamic` rigged Mixamo `.glb` (auto-upgrades when ready) |

Every newly introduced public boundary (`EncounterSpec`, `CombatantVisual`, `BattleAftermath`, `CutoutKeyer`, `BattleModelPort`, `df_rig::turn_glb_y`) must be documented in place and registered in `planning/built-interfaces.md` in the same commit that implements it.

---

## 8. Phased Delivery Roadmap (Shippable Slices)

### Phase 1 — Immediate Playability & Character Identity (`v0.6.4` – `v0.6.5`)
*Goal: Eliminate AI autopilot, replace hardcoded Church+Bandits with the real scene's enemies, and put our actual heroes & NPCs on the battlefield and phones.*

1. **Step-0 Atomic Pre-Claim (`ALPHA-152`, `v0.6.4`):**
   - Add `claimed_heroes: Option<Vec<String>>` to `POST /battle/launch/{level}` (`df-battle-host/src/{routes.rs, arena.rs}`) and pass all human-seated hero IDs from `df-table-host/src/battle_session.rs` (excluding future `Holder::AiCompanion` seats).
   - **Verify:** Integration test confirming step 0 has `battle.hand.controlled[hero_id] == true`, first tick pauses on human hero with legal offer, and first attack pauses on `draw_waiting` until phone calls `/roll`.
2. **Dynamic Scene-Matched SRD Roster (`v0.6.5`):**
   - Add `battle.encounter` ECS resource in `df-battle-script` (`BattleConfig::encounter`) and dynamic enemy/ally/lighting/surprise spawning in `assets/battle/scripts/encounter.lua` using all 330 SRD 5.2.1 stat blocks.
   - Add `EncounterSpec` closed schema + `judge_encounter_spec` in `df-table-host/src/narrative/encounter_plan.rs`, wired into BOTH `seat_roll_initiative` (`Roll Initiative` button) and `turn_loop.rs` (`combat_trigger`).
   - Map `setting_archetype` across all bundled arenas (`church`, `barn`, `ghost-town`) + apply `lighting`/atmosphere grade overrides.
   - **Verify:** Unit tests on `EncounterSpec` validation (reject unknown statblock IDs, clamp CR to party tier, zero keyword matching), Lua tests in `assets/battle/scripts/tests/`, and live playtest tapping `Roll Initiative` in a tavern vs. sewer.
3. **Real Hero & NPC Portraits + Custom Billboard Standees (`ALPHA-153`, `v0.6.5`):**
   - Add `CombatantVisual` to `CombatantView` (`df-battlefield/src/wire.rs`) and `HeroEntry`/`HeroSheet`/`OrderEntry` (`df-battle-hand/src/wire.rs`).
   - Build `StudioBackdropKeyer` in `df-table-host` to crop & key `ref-<hero>.png` into cached `256x384` `standee-<hero>.webp` (`$0`), and serve hero `head-<hero>.png` + NPC `npc-portrait-*.png` as `portrait_url`.
   - Remove hardcoded `"hero-3".."hero-9"` demo-model overrides from `vfx/manifest.json` when `visual.standee_url` is present.
   - Add dynamic texture-array layer upload to `df-battlefield/src/vfx_stage.rs` + melee lunge/recoil tweening, wire `portrait_url` into `turn_order_page.rs`/`intro_page.rs`/`pause_page.rs`, and render hero portrait in `df-battle-hand/src/draw.rs`.
   - **Verify:** WASM builds (`df-battlefield`, `df-battle-hand`), live visual inspection on TV + mobile confirming custom hero standees stand cleanly on base rings and Look Studio portraits appear in Initiative Ladder and Phone Hand.

### Phase 2 — Async 3D Hero Figures, Interactive Initiative & Rich Aftermath (`v0.6.6`)
*Goal: Make every custom hero come alive as a rigged 3D miniature (built silently during creation/lobby) and make entering, fighting, and leaving combat feel like one continuous living tabletop.*

1. **Async Hero 3D Model Pipeline at Look Studio `Lock in` (`ALPHA-154`):**
   - Port `development/battle-model-turn.py` into pure Rust `df_rig::turn_glb_y(&[u8], f32)` in `crates/df-rig/src/glb.rs`.
   - Add `ModelKind::Model3d` to `df-commerce` + `df-table-host/src/spend.rs` and implement `trait BattleModelPort` (`FalBattleModelAdapter` + `FakeBattleModelAdapter`) with strict pre-quote reservation and zero retries.
   - Extend `LookStudio::lock_in` (`PackItem::{TposeFront, TposeBack, Model3d}`) to generate `tpose-front-<id>.png` + `tpose-back-<id>.png`, run Tripo multiview (with `h3.5` single-view fallback) -> `turn_glb_y(-90°)` -> Meshy Mixamo auto-rig -> server-side `df-rig` validation -> `model-hero-<id>-rigged.glb`.
   - Add `ModelStage::want_dynamic` in `df-battlefield` + `model_hip_height_m` support in `df-battle-host/src/models.rs` so custom hero `.glb`s load dynamically with zero restart and fall back cleanly to the `$0` cutout standee if combat starts before rigging finishes.
   - **Verify:** Unit tests for `turn_glb_y`, `FakeBattleModelAdapter` metering/deduplication/cancellation, WASM build of `df-battlefield`, and live end-to-end test locking a custom hero in Look Studio and watching them animate with shared Mixamo clips on the 3D battlefield.
2. **Interactive Multi-Player Initiative Phase:**
   - Split `rules.begin` into `phase = "initiative"` -> `phase = "running"` so claimed human phones simultaneously show **`Roll Initiative (1d20 + DEX)`** and toss Jolt 3D dice onto the TV before Round 1 starts.
3. **Allied & Non-Combatant NPCs + Subdue/Retreat Stakes:**
   - Wire `EncounterSpec.allies` (`player = false`, cover-seeking AI for `non_combatant`), non-lethal `subdue_or_drive_off` knockouts, and `survive_and_escape` retreat zones in `outcome.lua` / `tactics.lua`.
4. **Full `BattleAftermath` Return Loop (`ALPHA-141` integration):**
   - Add `GET /battle/aftermath/{level}` on `df-battle-host`, feed `InboxEntry::SystemBattleAftermath` into `turn_loop.rs`, update `RoomState.occupants` + `visual_condition` + `WorldBook` loot, and auto-render a fresh post-battle scene plate.
5. **Expanded Splat Arena Library (6–8 Core Archetypes):**
   - Bundle Tavern Taproom, Market Alley, Sewer Undercroft, and Forest Road/Bridge SOG arenas with voxel grids and matched ambience/music.
6. **AI Party Companion Integration (`ALPHA-118`):**
   - Keep AI companions unclaimed in `df-battle` while pushing `battle.stances` (`guard | focus_target | conserve_spells | heal_first`) from the Host phone (companions reuse pre-bundled static `.glb`s at `$0` extra cost).

### Phase 3 — Bespoke Scene-to-Battlefield & Recurring Boss 3D Miniatures (`v0.7+`)
*Goal: Every unique narrative room becomes its own playable battlefield, and recurring campaign villains can get custom 3D figures too.*

1. **2.5D Projected Tabletop Battlemaps (`LevelFormat::ProjectedBoard`):**
   - Generate a cached top-down tactical battlemap directly from the active narrative scene plate + `RoomBlueprint` zones (~6–10 s, ~$0.04, cached on `PlaceNode`), rendered on a 3D board plane under existing 3D standees, rigged heroes, VFX, and Jolt dice when no curated splat matches a bespoke room.
2. **Async Pre-Warmed 3D Splats for Major Boss Sites:**
   - Background generation/import of custom SOG splats for marquee campaign boss rooms before the party reaches them, stored on `PlaceNode.battle_level`.
3. **Recurring Campaign Villain 3D Models & Weapon Socket Attachments:**
   - Optionally trigger the same `ALPHA-154` T-pose -> Tripo -> Mixamo pipeline for named campaign bosses, and attach class weapon meshes to `ModelStage`'s existing `BodyAnchors` hand sockets.

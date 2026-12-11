# Scene Plate Cast & Budget Synchronization Architecture (`ALPHA-134`)

- **Status:** Design Blueprint (Ready for Phased Implementation)
- **Date:** 2026-12-11
- **Problem Statement:** *"The display plate is wrong, and it's breaking immersion a little bit. We're going to have to figure out how to keep the characters in sync with the limited token count."*
- **Governing Constraints:**
  - Hard provider image-input caps: `CODEX_MAXIMUM_PICTURES = 5` (`crates/df-table-host/src/imagegen/limits.rs:30`), `DEFAULT_REFERENCE_CAP = 5` (`limits.rs:37`), `df-imagery::backends::api::openai::MAXIMUM_REFERENCES = 4` (`crates/df-imagery/src/backends/api/openai.rs:33`).
  - Hard scene prompt length cap: `MAXIMUM_SCENE_PROMPT_CHARS = 3_400` (`crates/df-table-host/src/narrative/scene_plate.rs:58`) to stay safely under `FORGE_IMAGE_MAXIMUM_DESCRIPTION_CHARACTERS = 4_000` after `ImageRequest::sent_text` appends reference and purpose directions.
  - Full-stack Rust only, swappable provider edges, zero keyword/prose matching for gameplay or continuity decisions, zero proper character names in image prompts (prevents painted signboards), PG-13 safety lock preserved.

---

## 1. Root Cause Analysis: Why Characters Drift or Drop Today (Quantified)

### 1.1 Image Reference Slot Starvation & Token Inflation

Today, `spawn_scene_plate_render` (`crates/df-table-host/src/narrative/scene_plate.rs:1451-1474`) attaches each visual reference as a separate input image file:

| Input Role | Count in Live Play | Slots Consumed Today | Current Failure Mode |
|---|---:|---:|---|
| Continuity base (`anchor_media` / latest plate) | `0–1` | `1` on edits | Leaves only `ref_room = 4` slots under `CODEX_MAXIMUM_PICTURES = 5`. |
| Seated heroes (`ref-*.png` / `portrait-*.png`) | `3–6` | `3–4` (capped) | **5-hero party drops Seat 5** on every edit; **6-hero party drops Seats 5 & 6** on every edit (and Seat 6 even on fresh renders). Logged as `left_out=1..2`. |
| Named NPCs (`ALPHA-113` `npc-portrait-*.png`) | `1–4` | **`0` (never attached!)** | `ALPHA-113` caches NPC portraits in `WorldAtlas::npc_portraits`, and SAM3 `build_identify_candidates` reads them, **but `spawn_scene_plate_render` never attaches them to `ImageRequest::following()`**. NPC faces and clothing re-hallucinate on every fresh plate or re-angle. |
| Focal clues / items (`ThingReference`) | `0–2` | `0` | Zero slots left once 4 heroes + 1 base are attached. |
| **Total visual identities needed** | **5–11** | **Hard cap: 5** (4 on durable OpenAI edit) | **1–6 active cast members have zero visual reference on every render.** |

#### Hidden Multi-View Sheet Amplification (`sheet_view`)
`LookStudio` generates `16:9` three-view turnaround sheets (`ref-<hero>.png`: left = Front close-up, middle = Three-Quarter knees-up, right = Full-Length head-to-feet). In `ImageGenerator::make_and_store` (`crates/df-table-host/src/imagegen/service.rs:723-728, 957-963`):
- **On edits (`base.is_some()`):** `person_view` returns `Some(SheetView::Front)` — cropping only the left 1/3 (head-and-shoulders). The model **loses the hero's armor, cloak, tunic, trousers, and boots**, causing costume drift across turns.
- **On fresh renders (`base.is_none()`):** `person_view` returns `None` — sending the **entire `16:9` 3-view sheet** per hero. As `df-imagery/src/sheet_view.rs:3-4` notes, showing 3 views of one person risks the model painting that hero 2–3 times, while also sending 3× the pixels per hero.

#### Input Token & Billing Impact Across Backends
- **`codex-cli` (`df-imagery::oneshot` + `CodexBackend`):** Every attached `localImage` in `turn/start` (`df-imagery/src/backends/codex_cli/protocol.rs:462-466`) is tokenized into the Codex orchestrator's multimodal context **before** invoking `image_generation`. Those `input_tokens` flow directly back into `ImageGenerator::make_and_store` (`service.rs:779-785`), which bills `flat_supplier.max(image_token_supplier_micro_usd(...))` at **`$8.00 / 1M` input tokens** (`crates/df-commerce/src/margin.rs:267-274`, `content/pricing.json`). Sending 5 separate high-res images (~1,000–1,500 vision tokens each) burns **`~5,000–7,500` image input tokens** (`~$0.04–$0.06` input alone before output tokens) and adds multi-second `localImage` encoding/staging latency.
- **`openai` (`gpt-image-1` / `gpt-image-2.5-*` / `gpt-image-2.6-flare`):** Multipart `/v1/images/edits` bills `image_input` at `$8.00/1M` tokens and `image_output` at `$30.00/1M` tokens (`content/pricing.json:5-14`). Each additional reference image scales `image_input_tokens` linearly and increases multipart payload size (4 raw PNGs = 4–12 MB).
- **`fal.ai` (`flux-pro/kontext/max/multi`, `$0.08/image` flat) & `forge` (Qwen Image 2.1):** Flat/local cost, but cross-attention dilutes sharply above 2–3 input images and inference latency/VRAM scales with input image count.

---

### 1.2 Prompt Character Budget Starvation (`3,400` Chars)

Today, `build_room_plate_prompt` (`crates/df-table-host/src/narrative/scene_plate.rs:1048-1277`) builds a `body` string and then calls `append_tail_preserving_heroes_and_closing`, which computes `budget = 3_400 - tail.len()` and **hard-truncates `body` from the end** (`truncate_chars(body, budget)`).

Measured character consumption from the exact constants in `scene_plate.rs` and `crates/df-table-host/src/movement/brief.rs`:

| Prompt Component | Source Constant / Builder | Current Chars | Truncatable Today? |
|---|---|---:|---|
| Edit/Camera header + `lens_spec` | `scene_plate.rs:813-844, 1059-1074` | `200–450` | Only if budget < 450 |
| `BriefStyle::default().direction` | `movement/brief.rs:284-294` | **`619`** | Never (sits at start of `body`) |
| `Current action:` (`visual_beat`) | `MAXIMUM_VISUAL_BEAT_CHARS` (`320`) | `100–338` | Rarely |
| `Party staging:` | `scene_plate.rs:1104-1148` | `160–240` | **Yes — clipped at 5–6 heroes!** |
| `Room occupants:` (1–4 NPCs) | `scene_plate.rs:1150-1175` | `150–600` | **Yes — clipped at 4–6 heroes!** |
| `RoomBlueprint` (arch, light, palette, entry, 4–8 zones) | `scene_plate.rs:1177-1218` | `700–1,450` | **Almost ALWAYS clipped!** |
| `Persistent room changes:` | `scene_plate.rs:1220-1224` | `80–300` | **Almost ALWAYS clipped!** |
| **Non-truncatable `tail`:** | | | |
| — `People in the scene:` (up to 6 × 193 chars) | `MAXIMUM_HERO_INLINE_CHARS` (`180`) | `602` (3p) / `795` (4p) / **`1,181` (6p)** | Protected |
| — `HOUSE_EYE_LINE_DIRECTION` | `scene_plate.rs:61-66` | **`266`** | Protected |
| — `HOUSE_POSTURE_DIRECTION` | `scene_plate.rs:70-74` | **`187`** | Protected |
| — `style.writing` | `movement/brief.rs:295-298` | **`95`** | Protected |
| — `HOUSE_PHOTOREALISM_CLOSING` | `scene_plate.rs:77-82` | **`287`** | Protected |

#### Quantified Failure Modes in the Current Prompt
1. **Fixed boilerplate eats 56% of the entire budget (`~1,905 chars`):** `BriefStyle::direction` (`619`) and `HOUSE_PHOTOREALISM_CLOSING` (`287`) duplicate the exact same camera/film/skin/matte/lighting directives (~380 chars wasted verbatim!).
2. **With 6 seated heroes:** `tail` consumes **`2,020 chars`**, leaving only **`1,380 chars`** for `body`. Header + `BriefStyle::direction` (`~1,050`) + `Current action` (`330`) = **`1,380 chars`** — **100% of `Party staging`, `Room occupants`, `RoomBlueprint`, and `Persistent room changes` are silently deleted!**
3. **With 4 seated heroes:** `tail` consumes **`1,634 chars`**, leaving **`1,766 chars`** for `body`. Header (`1,050`) + Action (`330`) + Staging (`200`) = `1,580`, leaving only `186 chars` for all NPCs, room geometry, and state changes — **NPCs #2–#4 and the entire `RoomBlueprint` are silently chopped mid-sentence!**
4. **Disconnected cast representation:** Heroes sit at the very end (`People in the scene:`) separated by 1,000+ chars from `Party staging` and `Room occupants`, with **no total headcount lock** (`"Exactly N people"`), **no per-hero zone/gaze binding**, and **no reference-to-character mapping** (`top-left = ...`).

---

### 1.3 Continuity Base Lock-In vs. Cast Changes

In `turn_loop.rs:2787-2810` and `turn_loop.rs:1390-1398`, `ContinuityMode` only breaks continuity (`FreshAction`, `base = None`) on `MusicMood::CombatStart` or dramatic danger/tension wide shots (`should_break_continuity_for_action`, `scene_plate.rs:884-898`). It **never inspects whether the room's cast changed**:

- **NPC enters the room (`OccupantDelta::Upsert`):** Turn 1 renders `anchor_media` with 3 heroes + Baker. Turn 3, Edric enters. `ContinuityMode::PreferAnchor` edits `anchor_media` (which has no Edric). Image-edit models preserve the pixel layout of `base`, so Edric is either omitted or morphed out of an existing hero.
- **NPC leaves the room (`OccupantDelta::Remove`):** Jory leaves on Turn 4, but `anchor_media` still contains Jory. Editing `anchor_media` leaves Jory painted as a ghost bystander.
- **Hero joins/leaves seat mid-session:** `anchor_media` locks in the old party size.
- **Clock refresh (`turn_loop.rs:1397`):** Unconditionally hardcodes `ContinuityMode::PreferAnchor`.
- **Permanent anchor poisoning (`WorldAtlas::record_plate`, `atlas.rs:1342-1359`):** Once `anchor_media` is set on the first plate of a place, it is **never updated** even if the cast permanently changes or SAM3 proves the anchor dropped a character.

---

## 2. Composite Cast Contact Sheet (`$0` Server-Side Stitching)

### 2.1 Core Idea: Collapse N Character References into 1 Cast Contact Sheet

Instead of sending 3–6 separate hero images (and dropping remaining heroes + all NPCs), stitch **every active seated hero + every portrait-cached active NPC** (up to **10 characters**: 6 heroes + 4 NPCs) into a single, clean, content-addressed **Cast Reference Sheet** (`cast-<16hex>.png`) on the server using the Rust `image` crate (`=0.25.10`, already compiled with `opt-level = 3` in `Cargo.toml:43-64` and already a dependency of `df-imagery`).

```
BEFORE (up to 5 images, drops Seat 5-6 + ALL NPCs):
  [0] anchor_plate.png       (1536x1024)
  [1] ref-hero-1.png         (cropped Front only on edit -> loses clothes!)
  [2] ref-hero-2.png         (cropped Front only on edit -> loses clothes!)
  [3] ref-hero-3.png         (cropped Front only on edit -> loses clothes!)
  [4] ref-hero-4.png         (cropped Front only on edit -> loses clothes!)
  [x] ref-hero-5.png         DROPPED
  [x] npc-portrait-edric.png NEVER ATTACHED

AFTER (2 images max, ZERO dropped heroes, ZERO dropped portrait-cached NPCs):
  [0] anchor_plate.png       (1536x1024, only when continuity base is valid)
  [1] cast-<sha16>.png       (1536x1024 adaptive grid of up to 10 ThreeQuarter/Portrait tiles)
  --- 3 slots still FREE under CODEX_MAXIMUM_PICTURES = 5 (e.g., for ALPHA-125 clue props!) ---
```

### 2.2 Pure-Rust Module & Caching Contract

- **New pure pixel module:** `crates/df-imagery/src/cast_sheet.rs` (sibling to `crates/df-imagery/src/sheet_view.rs`).
  - Zero network calls, zero filesystem I/O, zero new crate dependencies (uses `image`, `sha2` already in `df-imagery/Cargo.toml`).
  - Enforces the exact same image-bomb decode bounds as `sheet_view.rs` (`MAX_IMAGE_DIMENSION_PX = 16_384`, `MAX_DECODE_ALLOC_BYTES = 128 MiB`, `MAXIMUM_OUTPUT_PIXELS`).
- **Tile Extraction (`CastTileView`):**
  - Multi-view hero sheets (`width * 2 >= height * 3`, i.e., `16:9` `ref-*.png`):
    - **Default (`Ensemble` / `Wide` / `LowAngleHeroic` / `DetailInsert`):** Extract `SheetView::ThreeQuarter` (middle third, knees-up). This gives the image model **both sharp facial identity AND full torso/cloak/armor/gear silhouette** in one view—eliminating both the `Front`-only clothing amnesia on edits and the 3-view cloning bug on fresh renders!
    - **Close-up (`TightDramatic` / `TwoShot`):** Extract `SheetView::Front` (left third, head-and-shoulders) for maximum facial/eye detail.
  - Single-view portraits (`portrait-*.png`, `head-*.png`, `npc-portrait-*.png`): `sheet_view` returns `Ok(None)` -> used whole without slicing.
- **Adaptive Grid Layout on Native `1536x1024` (3:2) Canvas:**

| Total Visual Cast (`N`) | Grid (`cols × rows`) | Tile Size (px, `16px` gutter) | Tile Aspect | Positional Prompt Labels |
|---:|:---:|:---:|:---:|---|
| `1` | *(No sheet — pass cropped single image directly)* | Native crop | ~`2:3` / `3:4` | `Reference person` |
| `2` | `2 × 1` | `744 × 992` | `3:4` | `left`, `right` |
| `3` | `3 × 1` | `492 × 992` | `1:2` | `left`, `middle`, `right` |
| `4` | `2 × 2` | `744 × 488` | `3:2` *(or `4 × 1` `366×992` — see note)* | `far-left`, `center-left`, `center-right`, `far-right` |
| `5–6` | `3 × 2` | `492 × 488` | `1:1` | `top-left`, `top-middle`, `top-right`, `bottom-left`, `bottom-middle`, `bottom-right` |
| `7–8` | `4 × 2` | `366 × 488` | `3:4` | `top-1..4`, `bottom-1..4` (row-left-to-right) |
| `9–10` | `5 × 2` | `292 × 488` | `3:5` | `top-1..5`, `bottom-1..5` (row-left-to-right) |

> **Geometry Note for `N = 4`:** A `4 × 1` strip (`366 × 992` per tile on `1536 × 1024`) preserves vertical portrait aspect (`~3:8` -> center-cropped `366 × 549` or full-length `366 × 992`) much better than `2 × 2` landscape cells (`744 × 488`), avoiding cropping off heads/chests! Prefer **`4 × 1`** with `SheetView::FullLength` / `ThreeQuarter` for `N = 4` (`far-left`, `center-left`, `center-right`, `far-right`), and `3 × 2` (`492 × 488`, upper-body/three-quarter aspect-preserved fit on neutral `#D8D8D8` matte — **contain-fit with top-aligned head anchor, NEVER squashed or face-clipped**) for `N = 5..6`.

- **Content-Addressed Cache (`0ms` on Unchanged Cast):**
  - Compute SHA-256 over `(CAST_SHEET_REVISION, tile_view.key(), ordered list of (member_file_name, file_len, file_mtime_or_sha256))`.
  - Store in `media_dir` as `cast-<first_16_hex>.png` (passes `check_picture_name` and `MAXIMUM_NAME_CHARS` cleanly).
  - Before stitching, check `is_existing_media_picture(&media_dir, &cache_name)` -> **`0ms` disk-cache hit** on every subsequent turn with the same cast!
  - On cache miss, execute `compose_cast_sheet` on `tokio::task::spawn_blocking`: takes **`~15–45ms`** (`opt-level = 3` on `image`/`png`/`fdeflate`), **`$0.00` supplier cost**.

### 2.3 Guardrails Against Contact-Sheet / Grid Bleeding into Scene Plates

A naive contact sheet with dark borders, drop shadows, or printed text labels (`"HERO 1"`) causes image models to occasionally output split-screen panels, collages, or floating text numbers. We eliminate this with **four layered guardrails**:

1. **Borderless, Text-Free Studio Matte (Option A — Recommended Default):**
   - **Zero text, zero numbers, zero black border lines, zero frames** drawn onto the PNG.
   - Tiles sit on a flat neutral light-grey matte (`#D8D8D8`, matching `assets/playground/look/studio.json`'s plain light grey studio background) separated solely by `16px` clean matte whitespace.
   - Each character is bound to their tile via **spatial grid position + compact visual tag** in the prompt (e.g., `"(cast sheet top-left: red-haired woman in dark leather coat)"`), never by an overlaid number painted onto pixels.
   - *Fallback experiment (only if 7–10 person casts show identity swaps in playtests):* narrow top-edge muted badge outside the portrait (`#1..#10`) paired with an explicit negative directive. Default stays 100% text-free.
2. **Dedicated Cast-Sheet Reference Direction (`ImageRequest::sent_text`):**
   - When a cast sheet is attached, replace the generic `REFERENCES_DIRECTION` with an explicit structural contract:
     > `"The attached cast sheet is a multi-person identity catalog arranged left-to-right, top-to-bottom on a neutral studio ground. Use each tile ONLY for that person's face, hair, build, age, and clothing inside ONE single continuous live-action scene; NEVER copy the sheet's grid layout, split-screen panels, studio background, or posed lineup."`
3. **Explicit Negative / Avoid Terms (`house_avoid_terms`):**
   - Append `"split screen"`, `"collage"`, `"contact sheet"`, `"grid layout"`, `"panel border"`, `"character lineup"` to `house_avoid_terms()` (sent via `negative_prompt` on Forge and folded into `Never show:` / `Avoid:` on Codex & OpenAI).
4. **Zero-Clone Single-View Cropping:**
   - Because each tile contains **exactly one view of one person** (never a 3-view turnaround), the model sees `N` distinct individuals on the cast sheet—matching the exact headcount declared in the prompt (`"Exact cast count: N people"`).

### 2.4 Quantified Comparison: Separate `ref-*.png` vs. Composite Cast Sheet

| Metric (Scenario: 4 Heroes + 2 Portrait NPCs + Room Anchor) | Today (`N` Separate Refs) | Phase 2 (1 Cast Sheet + 1 Anchor) | Delta / Impact |
|---|---:|---:|---|
| **Total image inputs sent** | `5` (hits Codex cap!) | **`2`** (`1` on `FreshCast`!) | **-60% images** (3 free slots) |
| **Heroes visually anchored** | `4 / 4` (`4 / 6` for 6p) | **`4 / 4` (`6 / 6` for 6p)** | **0 dropped heroes at max party** |
| **Named NPCs visually anchored** | **`0 / 2`** | **`2 / 2` (up to `4 / 4`)** | **Full NPC face/costume continuity** |
| **Hero outfit visible on edits?** | No (`Front` head-crop only) | **Yes (`ThreeQuarter` tile)** | **Eliminates costume drift** |
| **Est. `tokens_in` (image portion, OpenAI/Codex)** | `~5,000–7,500` | **`~2,000–2,800`** | **~55–65% fewer image input tokens** |
| **Est. image-input supplier cost (`$8/1M`)** | `~$0.040–$0.060` | **`~$0.016–$0.022`** | **Saves ~$0.025–$0.038/plate** |
| **Multipart upload payload** | `~5–14 MB` (5 PNGs) | **`~1.5–2.5 MB` (2 PNGs)** | **Faster request dispatch** |
| **Server stitching overhead** | `0 ms` | **`0 ms` (hit) / `~25 ms` (miss)** | **Negligible (`$0.00`)** |

---

## 3. Hard Per-Section Prompt Budget & Unified Active Cast Manifest

### 3.1 Eliminating Boilerplate Bloat & Silent Truncation

The root cause of `ALPHA-123` and `ALPHA-134`'s text drift is **unbudgeted free-form concatenation followed by tail-only truncation**. We replace `append_tail_preserving_heroes_and_closing` with a deterministic **6-section budgeted composer (`PromptBudget`)** whose reserved floors sum to **exactly `3,400` chars** (`MAXIMUM_SCENE_PROMPT_CHARS`).

First, deduplicate the ~380 chars of overlapping prose currently repeated across `BriefStyle::default().direction` (619 chars), `HOUSE_EYE_LINE_DIRECTION` (266 chars), `HOUSE_POSTURE_DIRECTION` (187 chars), and `HOUSE_PHOTOREALISM_CLOSING` (287 chars) while keeping **100% of every visual, photorealism, eye-line, posture, and PG-13 safety rule**.

### 3.2 Deterministic Section Budget Table (Hard Ceiling = `3,400` Chars)

| # | Section | Guaranteed Floor (chars) | Dynamic Slack Ceiling | Content Specification |
|---|---|---:|---:|---|
| **1** | **Camera & Style Core** | **`340`** | `340` | Fresh vs. continuity re-frame header + compact `CameraShot` lens spec + concise live-action 35mm film/skin/material core (`~160` chars, deduplicated from Closing). **Never truncated.** |
| **2** | **Action, Staging & Focal Eye-Line** | **`560`** | `640` | `Action:` (`visual_beat`, <= `260` chars) + `Staging:` (explicit `PartyStaging` zone, standing/posture rule, never-invent-table lock, <= `180` chars) + `Focus & gaze:` (explicit focal person/prop/threat all eye-lines converge on, <= `120` chars). **Never truncated.** |
| **3** | **Active Cast Manifest** *(Unified Heroes + NPCs)* | **`1,200`** | `1,500` | Exact headcount header (`"Cast (exact count: N people; H heroes, M occupants; no extra bystanders): "`, ~75 chars) + **one guaranteed compact line per visible hero AND per active `RoomOccupant`**. Per-character cap = `floor(available_cast_chars / N)` (e.g., `225` chars at `N=5`; `140` chars at `N=8`; `112` chars at `N=10`). **Zero characters ever dropped.** |
| **4** | **Room Geometry (`RoomBlueprint`)** | **`660`** | `900` | Architecture (<= `180`), Lighting & Palette (<= `160`), Entry threshold (<= `80`), Priority Layout Zones (<= `240`, **sorting occupied zones & party zone first** so active spatial anchors always fit before empty background zones!). |
| **5** | **Persistent State Changes** | **`260`** | `300` | Most recent `room_state.state_changes` (newest-first packing so latest physical alterations like broken shutters or spilled oil are never pushed out by old turns). |
| **6** | **House Closing & Guardrails** | **`380`** | `380` | `style.writing` (unreadable ink), concise photorealism/anti-CGI/anti-painting lock, contact-sheet anti-grid lock (`"single continuous cinematic frame, never a grid, collage, or split-screen"`), and PG-13 safety lock. **Never truncated.** |
| | **SUM OF GUARANTEED FLOORS** | **`3,400`** | **Capped at `3,400`** | **Mathematically impossible to overflow `3,400` chars or silently truncate any section.** |

#### Deterministic Slack Redistribution (Water-Filling)
When any section uses fewer chars than its guaranteed floor (e.g., `Persistent State Changes` = `0` chars on a fresh room -> `+260` slack; `Action/Staging` = `380` -> `+180` slack), unused slack flows in fixed priority order:
1. **Priority 1:** `Active Cast Manifest` (up to `+300` chars) — gives every cast member richer visual/posture detail.
2. **Priority 2:** `Room Geometry` (up to `+240` chars) — includes remaining non-occupied `RoomZone` descriptions.
3. **Priority 3:** `Action, Staging & Focal Eye-Line` (up to `+80` chars) — preserves fuller `visual_beat` phrasing.

### 3.3 Unified Active Cast Manifest Format (Zero Proper Names, Bound to Cast Sheet)

Each character (seated hero or active `RoomOccupant`) emits one deterministic, clause-clean line—**strictly omitting proper names** so zero signage/nameplates appear:

```text
Cast (exact count: 5 people; 3 heroes, 2 room occupants; no extra bystanders):
- [sheet top-left] woman human ranger, auburn braid, worn green wool cloak, leather quiver — standing at Entryway (foreground), facing the bread counter;
- [sheet top-middle] bearded dwarf fighter, braided brown beard, battered mail over wool tunic — standing at Entryway (foreground), hand near belt, watching the counter;
- [sheet top-right] tall elf wizard, silver hair, faded indigo traveling coat — standing at Entryway (foreground), gaze fixed on the boy by the counter;
- [sheet bottom-left] stout middle-aged man baker, flour-dusted linen apron, rolled sleeves — at Bread Counter (center), leaning forward over loaves, speaking toward the entryway;
- [sheet bottom-right] young boy, tousled brown hair, patched wool vest — at Side Stool (right), peering anxiously toward the heroes.
```

#### Structured Compact Hero Visual Tag (`compact_hero_tag`)
Today `append_party_visuals` slices `hero.description` raw at 180 chars, often cutting mid-word before mentioning hair or clothing. Instead, build a deterministic compact tag directly from structured `HeroRecord` + `LookDraft` fields when available:
- **Order of priority:** `<presentation> <species> <class>` -> `<hair/facial hair>` -> `<distinctive outfit/cloak/armor>` -> `<1–2 signature details (scar, mark, gear)>`.
- **Word-boundary truncation (`truncate_at_word_boundary`):** Never slices mid-word; trims cleanly at the last comma/space within `per_character_cap`.
- **Why short text works BETTER with a Cast Sheet:** Fine facial geometry, exact nose/eye/brow structure, and color palette come from the **pixels of the Cast Reference Sheet**; the 1-line text tag serves purely as a **cross-modal pointer** binding `[sheet top-left]` to `[zone + posture + gaze]`!

---

## 4. Cast-Delta Continuity Policy (`FreshCast` vs. `PreferAnchor`)

### 4.1 Pure Structural Cast Identity (Zero Keyword Matching)

Define a canonical, sorted cast signature (`CastSignature`) derived strictly from typed server state—never from prose or keyword scans:

```rust
/// Canonical sorted cast identity for a room plate (pure ID/slug set, zero prose parsing).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CastSignature {
    /// Sorted lowercase `persona_id` values of seated heroes present in the render.
    pub heroes: Vec<String>,
    /// Sorted lowercase `Speech::npc_voice_slug` values of `room_state.occupants` present.
    pub npcs: Vec<String>,
}
```

Extend `CachedPlate` (`crates/df-table-host/src/world/atlas.rs:490`) with backwards-compatible `#[serde(default)]` fields:

```rust
pub struct CachedPlate {
    pub media: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor_media: Option<String>,
    /// Canonical cast present when `anchor_media` was rendered (`ALPHA-134`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor_cast: Option<CastSignature>,
    /// Set `true` by the SAM3 cast-sync audit if `anchor_media` dropped required cast or
    /// showed departed ghosts (`ALPHA-134`). Forces `FreshCast` on the next beat.
    #[serde(default)]
    pub anchor_invalidated: bool,
    pub has_layout: bool,
    pub captured_turn: u64,
    pub dirty: bool,
}
```

### 4.2 Exact Continuity Mode Resolution (`ContinuityMode::FreshCast`)

Add `ContinuityMode::FreshCast` alongside `PreferAnchor`, `PreferLatest`, and `FreshAction`:

```rust
pub(super) enum ContinuityMode {
    PreferAnchor,
    PreferLatest,
    FreshAction,
    /// Render fresh (`base = None`) from locked `RoomBlueprint` + Composite Cast Sheet because
    /// the room's cast changed (NPC arrived/departed, party changed) or the anchor failed SAM3
    /// cast-sync verification (`ALPHA-134`). Promotes the resulting plate as the new anchor!
    FreshCast,
}
```

#### Deterministic Decision Tree (Used by BOTH Turn Renders AND Clock Refreshes)

Given `expected_cast: &CastSignature`, `cached_plate: Option<&CachedPlate>`, and optional `anchor_layout: Option<&SceneLayout>`:

1. **Combat / Dramatic Action Break (`FreshAction`):**
   - If `should_break_continuity_for_action(mood, camera_shot, dramatic_state_change)` -> **`ContinuityMode::FreshAction`** (`base = None`; does NOT replace anchor unless room has none).
2. **Cast-Delta or Invalidated Anchor Break (`FreshCast`):**
   - Compute structural cast delta:
     - `anchor_invalidated == true` (set by SAM3 audit), **OR**
     - `anchor_cast` exists AND `anchor_cast != expected_cast` (any NPC added, any NPC removed, or seated hero set changed), **OR**
     - `anchor_layout` exists AND (`!layout_covers_npcs(anchor_layout, expected_npcs)` OR `layout_contains_departed_npc(anchor_layout, expected_npcs)`).
   - If ANY hold -> **`ContinuityMode::FreshCast`** (`base = None`).
   - Emit structured audit log:
     `NARRATIVE continuity_fresh_cast place_id=<id> reason=<npc_added|npc_removed|party_changed|anchor_invalidated|layout_mismatch> added=[...] removed=[...]`
3. **Physical Room State Change (`PreferLatest`):**
   - Same cast, `dramatic_state_change == true` -> **`ContinuityMode::PreferLatest`**.
4. **Stable Cast (`PreferAnchor`):**
   - Same cast, valid anchor -> **`ContinuityMode::PreferAnchor`** (`base = anchor_media`, keeping `2` total images: anchor + cast sheet).

### 4.3 Anchor Promotion Rule on `FreshCast`

When a `FreshCast` render completes in `spawn_scene_plate_render`:
- `WorldAtlas::record_plate_with_cast(place_id, media, expected_cast, promote_anchor = true, turn)` **updates `anchor_media = Some(media)`, `anchor_cast = Some(expected_cast)`, and `anchor_invalidated = false`**.
- **Result:** Suppose Edric enters the bakery on Turn 3.
  - Turn 3 triggers `FreshCast` (`base = None`) -> renders cleanly from the locked `RoomBlueprint` + Cast Sheet (containing all heroes + Baker + Edric), and promotes Turn 3's plate to `anchor_media`.
  - Turns 4, 5, and clock refreshes see `expected_cast == anchor_cast` -> resume `PreferAnchor` editing from Turn 3's clean anchor! Zero ghost NPCs, zero painterly compounding, and Edric stays visually locked across every subsequent beat!

> **Design Note — Should `FreshCast` pass the old anchor as a secondary "room-only" reference?**
> **No (for Phase 1–2).** Passing an image containing the *wrong* cast as a reference—even with instructions to "ignore the people"—frequently leaks ghost silhouettes into diffusion/edit outputs. Because every visited place already has a write-once `RoomBlueprint` (locked architecture, lighting, palette, entry threshold, and screen-positioned `RoomZone`s) that is now **guaranteed never to be truncated** (Section 3.2), `base = None` + `RoomBlueprint` + Composite Cast Sheet produces a consistent room with an exact cast in **1 single image input**. Revisit only if playtests show unacceptable architectural drift on `FreshCast`.

---

## 5. Post-Render SAM3 Cast Sync Audit & Self-Healing

### 5.1 Zero-Cost Verification on Existing SAM3 Output

`spawn_sam3_background_scan` (`crates/df-table-host/src/narrative/scene_plate.rs:1885-1986`) already runs SAM3 segmentation + `identify_plate_characters` on every completed plate. Immediately after identification finishes, run a pure-Rust, `<1ms`, `$0.00` audit (`audit_layout_cast_sync`):

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CastSyncStatus {
    /// All shot-required cast members present and 0 departed ghosts detected.
    Synced,
    /// Non-focal background characters omitted on a tight/two-shot/insert lens (expected).
    Degraded,
    /// Focal speaker missing, wide/ensemble cast dropped, departed ghost present, or clones.
    Drifted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CastSyncAudit {
    pub status: CastSyncStatus,
    pub expected_count: usize,
    pub detected_regions: usize,
    pub matched_heroes: Vec<String>,
    pub missing_heroes: Vec<String>,
    pub matched_npcs: Vec<String>,
    pub missing_npcs: Vec<String>,
    pub unexpected_ghosts: Vec<String>,
}
```

### 5.2 Shot-Aware Drift Rules (Zero False Positives on Close-Ups)

Pass `camera_shot: CameraShot` and `focal_speaker: Option<String>` into `PlateRenderSpec` -> `spawn_sam3_background_scan`. Evaluate purely against `layout.regions()` using `match_speaker_in_layout`:

| Condition | Applicable Shots | Verdict |
|---|---|---|
| `focal_speaker` (the NPC speaking/targeted on this beat) is NOT matched in `layout` | **ALL shots** | **`Drifted`** |
| Any labeled region matches a known story/atlas NPC who is **NOT** in `expected_npcs` (departed ghost!) | **ALL shots** | **`Drifted`** |
| Any expected `RoomOccupant` NPC is missing | `EstablishingWide`, `MediumEnsemble`, `LowAngleHeroic` | **`Drifted`** |
| Any seated hero is missing (`party <= 4`) OR `>= 2` heroes missing (`party 5–6`) | `EstablishingWide`, `MediumEnsemble`, `LowAngleHeroic` | **`Drifted`** |
| `detected_regions > expected_count + 2` (clone/crowd hallucination) | `EstablishingWide`, `MediumEnsemble`, `LowAngleHeroic` | **`Drifted`** |
| Background heroes/NPCs omitted while `focal_speaker` IS present | `TwoShot`, `TightDramatic`, `DetailInsert` | **`Degraded`** *(acceptable, do NOT invalidate anchor)* |
| All expected cast matched, 0 ghosts, reasonable region count | **ALL shots** | **`Synced`** |

### 5.3 Self-Healing Without Wasting Double Renders

When `audit.status == CastSyncStatus::Drifted`:

1. **NEVER auto-retry immediately:** Avoids burning 2× image credits (`$0.08–$0.16`) and avoids jarring back-to-back TV flashes mid-turn.
2. **Emit structured telemetry:**
   ```text
   NARRATIVE cast_sync_audit media=<file> shot=<shot> status=drifted expected=5 regions=3 missing_heroes=[hero-3] missing_npcs=[edric] ghosts=[]
   ```
3. **Invalidate the anchor & mark dirty in `WorldAtlas`:**
   - Call `atlas.invalidate_plate_anchor(&place_id, &media_file)`:
     - Sets `cached_plate.dirty = true` (so backtracking won't restore a broken plate).
     - If `cached_plate.anchor_media.as_deref() == Some(&media_file)` (or if the current render broke cast sync), sets `cached_plate.anchor_invalidated = true`.
4. **Automatic healing on the next beat:**
   - On the very next natural turn render or clock refresh, the continuity policy sees `anchor_invalidated == true` -> automatically switches to **`ContinuityMode::FreshCast` (`base = None`)** -> generates a clean full-cast plate from `RoomBlueprint` + Cast Sheet -> promotes the healed plate as the new `anchor_media`!
5. **Missing-character priority boost:**
   - Store `last_missing_cast: Vec<String>` transiently in `PlateSlot` (cleared on next render). On the healing beat, order those previously dropped characters **first** in the Active Cast Manifest (and top-left of the cast sheet if applicable) with `"clearly visible in frame"` emphasis (still zero proper names!).

---

## 6. Phased Implementation Plan

### Phase 1 — Quick Win: Budgeted Prompt + `FreshCast` + Single-View Cropping + SAM3 Audit (~1 Day)

Delivers immediate relief to prompt truncation, NPC/cast-change drift, costume amnesia, and anchor poisoning **before** writing any new raster stitching code.

| Target File | Exact Changes |
|---|---|
| `crates/df-table-host/src/narrative/scene_plate.rs` | 1. Replace `build_room_plate_prompt` + `append_tail_preserving_heroes_and_closing` with 6-section `PromptBudget` (`340 + 560 + 1,200 + 660 + 260 + 380 = 3,400`) + slack water-filling + deduplicated Style/Closing + unified `Active Cast Manifest` with exact headcount lock.<br>2. Add `compact_hero_tag` (word-boundary structured summary from `HeroRecord`/`LookDraft`).<br>3. Add `ContinuityMode::FreshCast`, `CastSignature`, and `resolve_continuity_mode` (pure structural diff).<br>4. Pass `camera_shot` & `focal_speaker` into `PlateRenderSpec` and `spawn_sam3_background_scan`; add `audit_layout_cast_sync` and `anchor_invalidated` self-healing.<br>5. In `spawn_scene_plate_render`, attach cached `ALPHA-113` NPC portraits (speaking NPC first) in any remaining reference slots before Phase 2 replaces per-person refs with the cast sheet. |
| `crates/df-table-host/src/world/atlas.rs` | Add `CastSignature`, `CachedPlate::{anchor_cast, anchor_invalidated}`, `WorldAtlas::record_plate_with_cast`, and `WorldAtlas::invalidate_plate_anchor` (fully backwards-compatible serde defaults). |
| `crates/df-table-host/src/narrative/turn_loop.rs` | Wire `resolve_continuity_mode` + `CastSignature` into BOTH `trigger_turn_plate_render` (`turn_loop.rs:2773`) AND clock refresh (`turn_loop.rs:1390`), plus pass `focal_speaker` and `camera_shot` into `PlateRenderSpec`. |
| `crates/df-table-host/src/imagegen/service.rs` | Update `person_view` (`service.rs:957`) so `Purpose::Plate` uses `SheetView::ThreeQuarter` by default on both fresh plates and edits (preventing 3-view cloning on fresh renders and preserving full outfit on edits), switching to `SheetView::Front` only when `SheetPick::Front` is explicitly requested (tight close-ups). |

**Phase 1 Impact:**
- **0%** silent truncation of `Party staging`, `Room occupants`, `Seated heroes`, or `RoomBlueprint` even at 6 players + 4 NPCs.
- **0** ghost NPCs or missing newcomers from stale `anchor_media` edits.
- **~30–40% fewer image input tokens** on fresh renders immediately (because `ThreeQuarter` 1/3 crop replaces full `16:9` 3-view sheets!).

---

### Phase 2 — Full Composite Cast Contact Sheet (`$0` Server-Side Stitching, ~1–2 Days)

Eliminates the 5-image reference bottleneck completely for up to **10 characters (6 heroes + 4 NPCs)** while cutting image input tokens in half.

| Target File | Exact Changes |
|---|---|
| `crates/df-imagery/src/cast_sheet.rs` *(new)* | Pure-Rust `compose_cast_sheet(entries: &[CastSheetEntry], options: CastSheetOptions) -> Result<CastSheetOutput, CastSheetError>`: bounded decode (`sheet_view` limits), automatic `SheetView` extraction for multi-view sheets, adaptive grid (`2×1`, `3×1`, `4×1`, `3×2`, `4×2`, `5×2` on `1536×1024`), top-aligned head-safe `Lanczos3` fit on flat `#D8D8D8` matte with `16px` gutters, zero text/borders, PNG encode + positional label list (`"top-left"`, etc.). |
| `crates/df-imagery/src/lib.rs` | Export `pub mod cast_sheet;`. |
| `crates/df-table-host/src/imagegen/model.rs` | Add `CastSheetMode` / `.with_cast_sheet(bool)` on `ImageRequest` so `sent_text` swaps `REFERENCES_DIRECTION` for the explicit anti-grid, positional cast-sheet contract when a cast sheet is attached (and keeps `maximum_prompt_chars` accurate). |
| `crates/df-table-host/src/movement/brief.rs` | Add anti-collage/grid terms (`"split screen"`, `"collage"`, `"contact sheet"`, `"grid layout"`, `"panel border"`, `"character lineup"`) to `BriefStyle::default().avoid` (or `house_avoid_terms` in `scene_plate.rs` so existing `brief` tests stay untouched). |
| `crates/df-table-host/src/narrative/scene_plate.rs` | 1. Add `ensure_cast_contact_sheet(media_dir, entries, view)` computing content-addressed `cast-<sha16>.png` cache key (`0ms` hit; `spawn_blocking` miss).<br>2. Bind each manifest character line to its exact tile position (`[sheet top-left]`, etc.).<br>3. Attach `base` (`0–1`) + `cast_sheet` (`0–1`) = **max `2` image inputs total**! |
| `planning/built-interfaces.md` | Document `df_imagery::cast_sheet::compose_cast_sheet` and `CachedPlate` cast-sync contract in the same commit per `AGENTS.md`. |

**Phase 2 Impact:**
- **100% cast coverage** for up to **6 heroes + 4 portrait-cached NPCs** (`0` dropped characters on every backend including Codex's 5-image cap and durable OpenAI's 4-ref cap).
- **~55–65% reduction in `tokens_in` image input tokens** on `codex-cli` and `openai` (`~$0.025–$0.038` saved per rendered plate).
- **3 image slots freed** under `CODEX_MAXIMUM_PICTURES = 5` for Phase 3 clue/prop `ThingReference` attachments (`ALPHA-125`).

---

### 6.1 Unit & Integration Test Matrix

| Test Name | Crate / Module | Verifies |
|---|---|---|
| `prompt_budget_never_drops_cast_staging_or_blueprint_at_max_party` | `df-table-host::narrative` | 6 verbose heroes (500-char Look Studio bios) + 4 verbose NPCs + 8 `RoomZone`s + 6 `state_changes` -> total `<= 3_400` chars; ALL 6 heroes, ALL 4 NPCs, `Party staging`, occupied `RoomZone`s, exact headcount `"10 people"`, and `HOUSE_PHOTOREALISM_CLOSING` are present; zero proper names appear. |
| `prompt_budget_redistributes_unused_slack_deterministically` | `df-table-host::narrative` | Empty `state_changes` and 2-hero party allocate slack to `Room Geometry` and `Active Cast Manifest` identically across repeated runs. |
| `continuity_mode_switches_to_fresh_cast_on_npc_arrival_and_departure` | `df-table-host::narrative` | Pure structural diff: adding Edric -> `FreshCast` (`base = None`); removing Jory -> `FreshCast` (`base = None`); unchanged cast -> `PreferAnchor` (`base = Some(anchor)`). Verified for BOTH turn renders AND clock refreshes. |
| `fresh_cast_promotes_new_anchor_and_preserves_subsequent_continuity` | `df-table-host::world::atlas` | `record_plate_with_cast(..., promote_anchor = true)` updates `anchor_media` + `anchor_cast` and clears `anchor_invalidated`; next unchanged turn keeps that new anchor. |
| `sam3_audit_flags_missing_speaker_and_departed_ghost_and_invalidates_anchor` | `df-table-host::narrative` | Wide shot missing Hero 3 -> `Drifted` + `anchor_invalidated = true`; `TwoShot` missing background Hero 3 but containing speaking NPC -> `Degraded` (anchor stays valid!); `TwoShot` missing speaking NPC -> `Drifted`; departed NPC present -> `Drifted`. |
| `compose_cast_sheet_covers_2_to_10_members_with_exact_grid_and_positions` | `df-imagery::cast_sheet` | Synthetic multi-color 3-view (`1665×928`) + portrait (`768×1024`) inputs for `N = 2, 3, 4, 5, 6, 8, 10`: output is exact `1536×1024` PNG, each tile contains only its expected `SheetView` color, `16px` neutral `#D8D8D8` gutters exist, and positional labels match row-major order. |
| `compose_cast_sheet_rejects_image_bombs_and_corrupt_bytes` | `df-imagery::cast_sheet` | Spoofed `10_000×10_000` PNG header and non-image bytes fail cleanly before decode allocation. |
| `cast_sheet_cache_key_is_content_addressed_and_hits_in_zero_work` | `df-table-host::narrative` | Same cast produces identical `cast-<16hex>.png` filename and reuses disk file; adding an NPC portrait or updating a hero sheet changes the hash immediately. |
| `image_request_with_cast_sheet_stays_under_codex_5_and_forge_4000_limits` | `df-table-host::imagegen` | 6 heroes + 4 NPCs + 1 continuity base produces `2` attached pictures (`<= 5` Codex, `<= 4` durable OpenAI) and `sent_text <= 4_000` UTF-16 code units on Forge. |

---

## 7. Operational & Telemetry Rollout Checklist

1. **Before/After Live Playtest Measurement:** Compare `IMAGEGEN stored ... tokens_in=` and `NARRATIVE cast_sync_audit ... status=` across a 10-turn 4-player playtest before Phase 1, after Phase 1, and after Phase 2.
2. **Success Criteria:**
   - `left_out=0` on 100% of scene-plate requests for parties up to 6 heroes + 4 NPCs.
   - `prompt_chars <= 3_400` with `0` truncated cast members or staging lines.
   - `cast_sync_audit status=synced` rate >= 85% on wide/ensemble shots (and 100% automatic next-beat anchor healing on `drifted`).
   - Average `tokens_in` per same-location plate reduced by >= 40% after Phase 2.

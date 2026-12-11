# Character Portraits, Cast Dossier & Living Upsertable Clues (`ALPHA-113`, `ALPHA-116`)

> Architectural blueprint synthesizing `ALPHA-113` (semi-permanent NPC character reference portraits), `ALPHA-116` (attributed `Talk` chat bubble portraits + Cast / People memory dossier), and living upsertable Clues for unmet persons of interest (e.g., Crone).

## 0. Key Codebase Reuse Points (Zero Parallel Copies)

1. **Automatic Media Signing (`crates/df-table-host/src/media_links.rs`):** `MEDIA_FIELDS = ["picture", "plate", "portrait", "sheet", "media", "art"]`. Every wire portrait field MUST be named **`portrait: Option<String>`** so `sign_answers` automatically HMAC-SHA256 signs every hero and NPC portrait on `/play/seat/view` and `/play/seat/pages`.
2. **Existing Phone UI Surfaces:**
   - `df-playground/src/phone_kit/talk.rs` + `draw/talk.rs`: `TalkPanel::turns()` already groups consecutive lines by speaker into `.ph-turn` blocks.
   - `df-playground/src/app/pages.rs`: `faces_of()` already computes instant SAM3 face crops (`speaker_card::portrait_crop`) from the active TV backdrop.
   - `df-playground/src/pages/screens.rs`: `live_more_links()` drives the `More` sheet, and `NavHistory` manages sub-page back navigation cleanly.
3. **Scene-Plate Reference Cap (`crates/df-table-host/src/imagegen/limits.rs`, `narrative/scene_plate.rs`):** Raising `DEFAULT_REFERENCE_CAP` from `3` to `5` (`CODEX_MAXIMUM_PICTURES = 5`, OpenAI `MAXIMUM_PICTURES = 10`) fits `[1 continuity base + 1–2 featured NPCs + 2–3 seated heroes]`.

## 1. Unified Portrait & Reference Strategy (`ALPHA-113` + `ALPHA-116`)

- **Single Canonical `1024x1024` Chest-Up Portrait (`Purpose::Portrait`, `Aspect::new(1, 1)`):**
  - Cost: `$0.04` supplier (`gpt-image-1` `1024x1024`) / `$0.006` (`flux-schnell`); **`0ms` turn latency** (async background `NpcPortraitQueue`, 1 concurrent job, aborted on session drop).
  - Filename: `npc-<session_tag>-<npc_id>.png` saved in `assets/media/` via `ImageGenerator::start` (gets provenance, `SessionPool` billing/gating, and `media_links` signing automatically).
  - Reused in **4 places**: `Talk` 34px bubble avatar, `People` Dossier header/card, `ALPHA-113` scene-plate `ImageRequest::following(...)` visual reference, and `CharacterRequest.portrait` for SAM3+VLM identification.
- **Closed-Schema Trigger Gating:**
  - `NpcPermanence::Recurring` (named quest-giver, clerk, innkeeper, rival, met suspect): enqueue portrait immediately on first in-person appearance.
  - `NpcPermanence::Transient` (background extra, generic guard): no auto-generation; auto-promotes to `Recurring` if they speak on `>= 2` distinct turns.
  - **Unmet / Rumored names (e.g. Crone):** NEVER enqueue a portrait until actually met in-world.
- **3-Tier Instant Fallback:**
  1. Canonical `npc-<tag>-<id>.png` (`PortraitStatus::Ready`),
  2. Live SAM3 crop from active TV backdrop (`faces_of()`) while `Pending` or for `Transient` NPCs in-room,
  3. Styled chamfered initial medallion (`.portrait-initial`) when off-room, capped, or pool-exhausted.
- **Bounds:** `DF_NPC_PORTRAIT_SESSION_CAP = 8` (max `$0.32` supplier / `$0.38` billed per session), persisted in `live-state.json`.

## 2. Attributed Portraits on `Talk` Chat Bubbles

- Extend `StoryLine` (`df-playground/src/seat/wire.rs`) and `Heard` / `SavedLine` / `PersistedHeardLine` (`seat/talk.rs`, `seat/live_state.rs`) with `#[serde(default)]` fields:
  - `speaker_id: Option<String>` (canonical `hero-<id>` or NPC slug; `None` for Storyteller),
  - `speaker_kind: LineSpeakerKind` (`Storyteller | Hero | Npc`),
  - `portrait: Option<String>` (resolved in `seat/routes.rs::story_of`, auto-signed by `media_links`).
- Mobile `.ph-turn` layout (`360px–430px`): compact 2-column grid (`34px` chamfered tappable avatar / Storyteller star emblem + full-width speaker header & stacked lines). Grouping consecutive lines keeps one avatar per turn. Tapping any NPC or Hero avatar/name opens `person-<speaker_id>` via `NavHistory`.

## 3. People Dossier vs. Living Upsertable Clues (Crone Boundary)

| Category | Example | Primary Home | Portrait Auto-Gen? | Cross-Link |
| :--- | :--- | :--- | :--- | :--- |
| **Met NPC** (seen/spoken to in-world) | Darren, Bram, Merren | **`People`** (`In this room` / `Everyone you've met`) | Yes (if `Recurring`, capped) | Bidirectional `linked_clue_id` sync |
| **Unmet / Rumored Name** | Crone (heard of, never met) | **`Clues`** (`kind: PersonOfInterest`) | **No (`$0`)** | Quiet `"Rumored names in Clues (N) →"` footer in `People` |
| **Promotion on Meeting** | Party meets Crone in person | Promoted to **`People`** AND linked in **`Clues`** | Enqueues portrait now | Inherits `lead_crone` facts & syncs live `summary` + `portrait` on both |

- **Living Upsertable Summaries (Zero Duplicate Clue Cards):**
  - Replace flat `story_leads: Vec<String>` with canonical `LivingClue` (`id`, `kind`, `title`, living `summary`, capped chronological `facts: Vec<KnownFact>`, `linked_person_id`, `picture`, `worked_out`, `first_turn`, `updated_turn`) and `NpcDossier` (`id`, `name`, `role`, `look`, `voice_gender`, `permanence`, `portrait`, `portrait_status`, `last_seen_place_id`, `last_seen_place_name`, living `summary`, `known_facts`, `linked_clue_id`, `updated_turn`), persisted in `live-state.json`.
  - Pass compact `active_clues` and `known_cast` into `build_turn_facts`; `StorytellerTurn` emits closed-schema `clue_updates` and `npc_memory_updates` that **reuse canonical IDs** to overwrite `summary` with the freshest complete synthesis and append server-stamped `KnownFact` provenance (`turn`, `place_id`, `source_speaker`).
  - **Hard Epistemic Firewall:** `NpcSpeech.npc_knows` and hidden DM secrets NEVER enter `NpcDossier` or `LivingClue`. Unmet names are forbidden in `scene_npcs` and rejected from `npc_memory_updates`.
  - **UI Freshness Cue:** Flag `updated = (updated_turn + 1 >= current_turn)` so `Clues` and `People` cards show an `"Updated"` badge whenever new knowledge refreshes a summary.

## 4. Phased Implementation Order

1. **Increment 1:** Canonical `speaker_id`/`speaker_kind`/`portrait` on `StoryLine` + `SavedLine` + `Talk` 34px chamfered portraits & SAM3 crop fallback.
2. **Increment 2:** `narrative/cast_memory.rs` living `LivingClue` + `NpcDossier` upsert engine, closed-schema `clue_updates` & `npc_memory_updates`, Crone unmet->met promotion, `live-state.json` persistence, and `ClueNote` freshness badge.
3. **Increment 3:** `narrative/npc_portrait.rs` bounded async `1024x1024` portrait worker (`DF_NPC_PORTRAIT_SESSION_CAP=8`), `DEFAULT_REFERENCE_CAP = 5`, scene-plate `npc_refs` attachment (`ALPHA-113`), and SAM3 `CharacterRequest.portrait` wiring.
4. **Increment 4:** `SeatPages.cast` + `rumored_count`, mobile `People` (`In this room` / `Everyone you've met`) & `person-<id>` Dossier views, 1-tap jump from `Talk` / `Clues` / `Map` / `Story`, and `ALPHA-109` linked player notes & quotes.

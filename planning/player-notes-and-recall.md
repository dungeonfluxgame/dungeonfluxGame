# Frictionless In-Scene Player Note-Taking & Contextual Recall (`ALPHA-109`)

> **Status:** Design Blueprint (Ready for Phased Implementation)
> **Scope:** `df-table-host` (`world/memory`, `seat_pages`, `seat/live_state`, `narrative`), `df-playground` (`pages/`, `phone_kit/`, `view/`, `app/`), `assets/playground/phone.css`
> **Related Docs:** [phone-and-creation.md](phone-and-creation.md), [living-atlas-map.md](living-atlas-map.md), [campaign-cinematics.md](campaign-cinematics.md), [long-horizon-state.md](long-horizon-state.md)

---

## 1. Audit of What Already Exists & Why Players Can't Find or Use It

A codebase audit reveals a partially built v1 Notebook that is buried behind menus, stripped of metadata, and loses all data on restart in Free Roam:

| Surface | Current Code | What's Broken / Missing Today |
| :--- | :--- | :--- |
| **Tab Navigation** | `df-playground/src/limits.rs:231` (`PHONE_TAB_SLOTS = 5`), `phone_kit/shell.rs:88-98` | Bottom bar fits 4 tabs (`Story`, `Act`, `Talk`, `Roll`) + `More`. `TabKey::Notebook` (`Notes`) is dead last (index 8 of 9), buried behind `More -> Notes`. |
| **`Act` Tab** | `df-playground/src/view/phone.rs:535-593`, `view/seat.rs:76-139` | Zero note-taking button, quick-pin trigger, or 1-tap link to Notes. Players must leave `Act` mid-play to write anything down. |
| **`Talk` Tab** | `df-playground/src/phone_kit/talk.rs:23-28`, `phone_kit/draw/talk.rs:82-101`, `pages/screens.rs:1117-1197` | `ThreadLine` drops `StoryLine::id`. Rendered speech bubbles (`<p class="ph-said">`) are plain non-interactive text — no 1-tap bookmark, no multi-bubble selection, no way to save a conversation exchange from `Talk`. |
| **`Story` & `Clues` Tabs** | `pages/screens.rs` (Journal & `ClueViewer`) | `"Story so far"` beats have `action: None`; `ClueViewer` has no `"Add note"` or linked player notes; pinned notes aren't surfaced in the Journal. |
| **Capture API (`NoteAsk`)** | `df-playground/src/pages/wire.rs:545-552`, `df-table-host/src/seat_pages.rs:1208-1292` | Only supports `Write { text }`, single-line `Keep { line }`, and `Snap`. Cannot save multiple speech bubbles together, cannot attach a player annotation to a kept quote, and exposes no edit/delete/pin/share actions (even though `world::memory::operations::delete` already exists). |
| **Free Roam Metadata & `Snap` Bugs** | `seat_pages.rs:1230-1278`, `pages/screens.rs:1232-1298` | (1) `keep_note` hardcodes `place: None`, `links: Vec::new()`, `tags: Vec::new()`. (2) `NoteAsk::Snap` reads `world::active_place_name` (`None` in Free Roam) instead of `WorldAtlas`, titling every snap `"The main screen"`. (3) `kept_card` omits `kept.text` completely, hiding Snap descriptions. |
| **Restart Durability Bug (Critical)** | `engine/routes.rs:235-236`, `seat/live_state.rs:68-94` | `LiveSessionCheckpoint` (`live-state.json`) does **not** persist `WorldDocument::memory`, and `keep_note` does not write a checkpoint — every player note is silently wiped on container restart in Free Roam. |
| **Wire Model (`Kept`)** | `df-playground/src/pages/wire.rs:213-222` | Only exposes `{ id, kind, seq, title, text, picture }` — no `place_id`, `place_name`, `people`, `quotes`, `turn`, `clue_id`, `category`, `pinned`, or `shared_by`. |

---

## 2. Zero-Friction Capture UX Across `Act`, `Talk`, `Story`, and `Clues`

**Design principle:** Capture takes **1 tap** during fast couch play, never blocks or consumes the player's turn, never requires typing, and always preserves authentic server-verified attribution.

### A. `Act` Tab: 1-Tap `"Take a note"` + Expandable Quick Sheet
Place a compact utility strip inside `ph-act-live` (below suggested action cards / above the composer dock):
- **Primary 1-Tap Button (`✎ Take a note`):**
  - **1-Tap Smart Snapshot (`NoteAsk::QuickPin`):** Zero typing. Server atomically snapshots:
    - The latest scene beat (most recent Storyteller narration and/or NPC speech line from `SeatTalk::story_lines(&hero)`),
    - Current canonical `place_id` + `place_name` from `WorldAtlas` (fallback `world::active_place_name`),
    - Speaking & present NPCs (canonical slug + learned display name),
    - Current `turn_number`,
    - Optional current TV scene plate thumbnail (`scene_backdrop()`, skipped cleanly if absent or close-up).
  - Shows a non-blocking 5s toast above the dock: `"Pinned: Merren Flint · Carters' Guild Office — [Add note] [Undo]"`.
- **Optional Inline Quick Sheet (on `Add note` or expanding the strip):**
  - **Last-3-Beats toggle chips** (pre-selecting the newest beat so players can bundle earlier lines in 1 tap).
  - **Optional 1-line annotation + Voice Mic button** (reusing existing `PLAY_SEAT_TRANSCRIBE` / `app::voice` so players can speak *"Don't trust Merren"* hands-free).
  - **Category chips:** `Lead` · `Person` · `Place` · `Promise` · `Suspicion` · `Clue`.
  - **Optional Clue link** (pre-populated from active Clue Board items) + **Private / Shared** toggle (`Private (just me)` default).
- **Secondary Shortcut (`Notes (N)`):** Opens the Notebook directly from `Act` in 1 tap (no more digging into `More -> Notes`).

### B. `Talk` Tab: Single-Bubble & Multi-Bubble Group Capture with Full Attribution
Upgrade `Talk` (`phone_kit/talk.rs`, `phone_kit/draw/talk.rs`, `pages/screens.rs`):
1. **Preserve Line Identity:** Carry `id: u64`, `selected: bool`, and `saved: bool` on `ThreadLine`. Render each speech bubble with `data-line-id="<id>"` and a subtle right-aligned bookmark icon (`✎` / `★`).
2. **Mode 1 — 1-Tap Single-Bubble Save:** Tapping a bubble's bookmark icon immediately sends `NoteAsk::KeepLines { line_ids: vec![id], ... }` and pops a non-blocking toast.
3. **Mode 2 — Multi-Bubble Group Selection (`"Select quotes"`):**
   - Tap `"Select quotes"` in Talk's header (or long-press any bubble) to toggle any contiguous or non-contiguous group of speech bubbles (`1`, `2`, `3` selection badges in `PagesUi.selected_lines: Vec<u64>`).
   - Sticky selection dock offers an optional 1-line note/clue tag, Category chips, optional Clue link, `Private / Shared` toggle, and **`Save as 1 note`**.
4. **Server-Authoritative Attribution Contract (Zero Client Trust):**
   - Client sends **only `line_ids: Vec<u64>`** (capped at `MAXIMUM_QUOTES_PER_NOTE = 12`).
   - Host deduplicates, sorts chronologically by `Heard.id`, looks up each line in `SeatTalk::story_lines(&hero)`, and resolves every speaker through `crate::seat::routes::speaker_names(state, &hero, &matched)` — preserving authentic verbatim text, learned-name epistemic privacy, and exact speaker attribution (`AttributedQuote { line_id, speaker, speaker_id, speaker_kind, text }`).

### C. `Story` (Adventure Journal) & `Clues` Tab Integration
- **Adventure Journal (`story_journal_panels`):** Add 1-tap bookmark (`PageTap::KeepLine(beat.id)`) on `"Story so far"` beats and display `"Pinned notes"` right below `"Current leads"`.
- **Clues Tab (`ClueViewer`):** Add `"Add note"` pre-bound to `clue_id`, show linked player/shared notes right below the clue description, and render clickable Clue pills on linked Note cards.

---

## 3. Making Notes Useful Later (Structured Metadata & Contextual Recall)

Every note auto-captures structured context at write time (**0ms, `$0` LLM cost**) and surfaces **at the exact moment it matters**:

| Field | Populated By (Pure Rust) | Used For Later Recall |
| :--- | :--- | :--- |
| `place_id` / `place_name` | `WorldAtlas` active node (fallback `world::active_place_name`) | Map node note count badges (`✎ 2`), Place detail card `"Your notes here"`, `"This place"` filter |
| `people: Vec<NotePersonRef>` | Union of non-narrator/non-self quote speakers + current scene NPCs | Automatic `"Your note on <NPC>"` recall chip on `Act` & `Talk` |
| `quotes: Vec<AttributedQuote>` | Host-resolved `line_ids` + `speaker_names` | Authentic attributed speech-bubble playback inside Notes & Recall cards |
| `turn_number: Option<u64>` | `NarrativeDirector::current_turn_number()` | Chronological context (`"Turn 46 · Carters' Guild Office"`) |
| `plate_media: Option<String>` | `scene_backdrop()` (optional thumbnail) | Visual memory anchor rendered **with** annotation text (fixing the hidden-text bug) |
| `clue_id` / `clue_name` | Explicit link from `ClueViewer` or Quick Note sheet | Bidirectional navigation between Notes & Clues |
| `category` / `pinned` / `shared_by` | Closed `NoteCategory` enum + toggle | Fast visual scanning, pinned-top sorting, `Private` vs `Shared by <Hero>` |

### Contextual Just-in-Time Auto-Surfacing
1. **On the Map (`atlas_map` & `atlas_detail_card`):** Show subtle note count badge on `MapNode`s with notes; show `"Your notes here"` + `"+ Note for <Place>"` inside `atlas_detail_card` (matched strictly by canonical `place_id`).
2. **When Re-Meeting an NPC (on `Act` & `Talk`):** Match canonical `NotePersonRef.id` against current `SeatPages.people` (zero keyword/substring matching!).
   - On **`Act`**: render a compact collapsible bar above the composer (`✎ Your notes here: Merren Flint (2) ▾`) that expands inline without leaving `Act`.
   - On **`Talk`**: when targeting an NPC in `"Who is here"`, show a collapsible `"Your notes on Merren (1)"` card right beneath `"Speaking to Merren Flint"`.
3. **In `Notes`:** Pinned section at top, filter chips (`All`, `Pinned`, `This place`, `People`, `Leads & Clues`, `Snaps`, `Shared`), instant client-side search (`pages-notes-search`), rich attributed quote bubbles, and inline `Pin` / `Edit` / `Share` / `Delete`.
4. **In Campaign Recaps (`planning/campaign-cinematics.md`):** Shared TV `"Previously on..."` recaps may include only **explicitly shared** party notes (never leaking private seat notes to the TV); personal journal briefs may also surface that seat's own pinned private notes.

---

## 4. Cost, Latency, Persistence & Privacy Guardrails

- **Zero LLM Cost & `<5ms` Latency:** 100% pure Rust snapshot of in-memory `SeatTalk`, `WorldAtlas`, `live_scene_people`, `scene_backdrop`, and `WorldBook` (`$0.00` compute pool impact).
- **Free-Roam & Restart Durability:** Persist `#[serde(default, skip_serializing_if = "BTreeMap::is_empty")] pub(crate) world_memory: BTreeMap<String, MemoryBook>` inside `LiveSessionCheckpoint` (`seat/live_state.rs`), trigger atomic `save_checkpoint` after every note mutation, and restore into `WorldBook` inside `restore_live_session`. In Postgres-backed campaigns, `SEGMENT_MEMORY` already commits atomically (single storage surface).
- **Strict Per-Seat Privacy:** Owner always comes from `SeatCaller` (`X-Df-Seat-Key`), never from request body. Private notes live in `world.memory[&hero]`; explicitly shared notes live in reserved owner `PARTY_NOTES_OWNER = "party"` carrying `shared_by`. Edit/delete on shared notes is restricted to the original author. Never log note text or quote contents.
- **Bounds (`world::memory::limits`):** `MAXIMUM_QUOTES_PER_NOTE = 12`, `MAXIMUM_PEOPLE_PER_NOTE = 16`, `MAXIMUM_ANNOTATION_CHARS = 2_000`.

---

## 5. Phased Delivery Roadmap & Test Matrix

### Phase 1 — Durable Persistence + 1-Tap `Act` Capture + `Talk` Single/Multi-Bubble Attributed Save (MVP)
- **Backend:** Extend `world/memory.rs` (`Memory`, `MemoryDraft`, `LinkKind`, `remove`, `update`), expose `NarrativeDirector::current_turn_number()` & `active_place_id_and_name()`, implement `QuickPin`, `KeepLines`, `Edit`, `Pin`, `Delete` + `WorldAtlas` place resolution in `seat_pages.rs`, and persist/restore `world_memory` in `seat/live_state.rs`.
- **Frontend:** Extend `pages/wire.rs` (`NoteCategory`, `AttributedQuote`, `NotePersonRef`, `Kept`, `NoteAsk`), add `id`/`selected`/`saved` & bookmark/multi-select UI on `phone_kit/talk.rs` + `draw/talk.rs`, add `Act` `"✎ Take a note"` quick strip + `Notes (N)` shortcut + toast in `pages/screens.rs` / `app/pages.rs` / `view/phone.rs`, and render attributed quote bubbles + Snap text in `notes()`.
- **Tests:** `quick_pin_free_roam_attaches_atlas_place_npcs_latest_beat_and_optional_plate`, `keep_lines_multi_bubble_preserves_chronological_order_and_learned_speaker_names`, `live_state_checkpoint_persists_and_restores_player_notes_across_restart`, `private_notes_never_leak_between_seats`, `df-playground` `PageTap` / multi-select DOM / Snap-text tests.

### Phase 2 — Contextual Just-in-Time Recall (Map, Re-Meeting NPCs, Clues & Search)
- Map `note_count` badges + `"Your notes here"` in `atlas_detail_card`; collapsible NPC recall chips on `Act` & `Talk` matched strictly by canonical `NotePersonRef.id`; `ClueViewer` `"Add note"` + linked notes; Notes filter chips + instant search.
- **Tests:** Canonical `place_id` map recall, canonical NPC slug recall chip (appears only when present, vanishes on leave, returns on revisit), bidirectional Clue linking.

### Phase 3 — Shared Party Notes, Voice-to-Note, Adventure Journal & Recap Integration
- `PARTY_NOTES_OWNER = "party"` shared notes + author-only delete/edit; reuse `PLAY_SEAT_TRANSCRIBE` mic for hands-free voice annotations; surface `"Pinned notes"` + beat bookmarks in `story_journal_panels`; pass shared-only highlights into campaign recaps.
- **Tests:** Shared vs private seat isolation, author-only shared mutation guard, recap private-note exclusion.

*(Update [built-interfaces.md](built-interfaces.md) with extended `NoteAsk` / `Kept` / `world::memory` contracts when Phase 1 lands.)*

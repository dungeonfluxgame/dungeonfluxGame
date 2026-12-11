# Living Atlas: World & Area Map Design for DungeonFlux

Status: Phase 1 approved for Alpha implementation (2026-12-11); Phases 2 and 3 saved for later exploration.

## Gameplay Modality Fit

DungeonFlux is played on a **shared living-room TV** (16:9 photographic live scene plates + SAM3 character bubbles + inline 3D tactical battle) with **phones as thin WASM controllers** and a **voice/text autonomous AI Storyteller**.

- **Why a Hierarchical Point-Crawl "Living Atlas" wins:**
  - Reject 5ft VTT grids for exploration (reserve tactical grids strictly for `df-battle-host` 3D combat).
  - Reject static AI-generated parchment as the primary map (breaks Free Roam improvisation and stalls 15–60s on every discovery).
  - Use a **server-authoritative typed node-and-edge graph (`WorldAtlas`)** rendered as crisp vector cartography using already-generated scene plates as circular node medallions.
- **Zero Keyword Matching:** All spatial transitions, discoveries, and location mutations come from closed-schema structured Storyteller output validated in Rust against canonical IDs and enums.
- **Zero Client Spoilers:** `Hidden` nodes and `Hidden` edges are never transmitted over the wire. `Rumored` nodes transmit only name, rumor note, coordinates, and dashed route hints.

---

## Phase 1 — Alpha MVP (Active Implementation)

Goal: Replace the single-string `current_location` + hardcoded zigzag phone map with a real server-authoritative `WorldAtlas`, instant `$0` backtracking via cached plates, structured Storyteller spatial updates, and interactive phone map travel.

1. **Canonical `WorldAtlas` Module (`crates/df-table-host/src/world/atlas.rs`)**
   - Types: `WorldAtlas`, `RegionAtlas`, `PlaceNode`, `PlaceEdge`, `PlaceScale` (`Region | Settlement | Site | Room`), `PlaceKind` (`Tavern | Market | Street | Landmark | Wilds | Dungeon | Room | Portal`), `DiscoveryState` (`Hidden | Rumored | Seen | Visited | Cleared`), `EdgeKind` (`Door | Street | Alley | Road | Trail | Stairs | Secret | Portal`), `EdgeState` (`Open | Locked | Blocked | Hidden`), `CompassDir` (`N | NE | E | SE | S | SW | W | NW | Inside | Outside | Up | Down`), `CachedPlate` (`media`, `has_layout`, `captured_turn`, `dirty`), `PersistedNpc`.
   - Deterministic Rust compass-offset layout solver (`[u8; 2]` in `10..=90`) that assigns stable coordinates once on discovery without node overlap.
   - Server-side fog-of-war projection helper that strips all `Hidden` nodes/edges and redacts unvisited details.
   - Free Roam starting seed (`lantern_crossroads` as `Visited`, plus `wayfarers_rest`, `charter_board`, `market_lane` as `Seen` connected edges) and authored story seed from `Story::scenes` + `Story::ways`.
   - Persistence in `LiveSessionCheckpoint` (`seat/live_state.rs`) so restarts preserve the full discovered graph, cached plates, and location NPCs.
   - **Canonical Narrator Room Blueprint & Persistent Room State (`ALPHA-062`, `ALPHA-063`):** On first arrival in a new place, the Storyteller designs and persists a structured room blueprint (`architecture`, `lighting`, `entry_threshold`, fixed spatial `zones`/affordances, `occupants` with room positions, `party_staging`, and persistent `state_changes`). **Balance of authority:** the Storyteller retains 100% creative freedom over the world, NPCs, surprises, and involuntary story events (e.g., ambushes, door interceptions, abductions/teleports into any location), while voluntary arrivals default `party_staging` to `Threshold` (standing by the opening) and never puppeteer voluntary hero choices (never auto-seat them for drinks/coffee or initiate dialogue on their behalf). Every display-plate render receives this tracked room state (and uses the room's anchor plate as continuity base for in-room updates) so layout, exits, NPC positions, and party posture stay visually consistent across turns and revisits.
2. **Instant Backtracking & Per-Location Plate Cache (`narrative/scene_plate.rs`)**
   - On moving to a `Visited` node with a non-dirty `cached_plate` present on disk: immediately emit `SceneChange::Image` with the cached `media` + restored `<media>.layout.json` SAM3 layout (`<100ms`, `$0`), restoring persistent `npcs`, `thing_notes`, and `open_hooks` into `DmLoopState`.
   - Only re-render (using `cached_plate.media` as continuity base when available) when `dirty == true` or no cached plate exists.
3. **Structured Spatial Deltas (`narrative/turn_loop.rs`)**
   - Inject compact `atlas_context` (current `place_id`, visible adjacent exits, bounded known visited/rumored places) into `build_turn_facts`.
   - Add closed-schema `spatial_update` (`stay`, `move_to_known`, `discover_and_move`, `travel_blocked`), `discoveries` (rumors/exits learned without moving), and `place_mutations` (unlock edge, mark `Cleared`, add/remove hooks, set `plate_dirty`).
   - Validate all IDs deterministically in Rust; compute `location_changed` via canonical `place_id` equality.
4. **Real Graph + Travel on Phone Map Tab (`seat_pages.rs` + `df-playground`)**
   - Extend `MapPlace` with server-assigned `x`, `y`, `visibility`, `summary`, `npcs`, `open_hooks`, `parent_id`, and add `edges: Vec<MapEdge>` (keyed by canonical `place_id`, not display name) to `SeatPages`.
   - Replace the hardcoded zigzag in `crates/df-playground/src/pages/screens.rs` with server `[x, y]` coordinates + real edges, add an inline node detail card (people last seen here, open hooks, rumor note, exits, and **"Go here"** button), and wire typed `SeatAction::Travel { place_id }` into the turn loop.

---

## Phase 2 — Late Alpha / Early Beta (Saved for Later Exploration)

1. **On-Demand Full-Table TV Atlas (`Part::TvMap` / `SceneChange::ShownMap`)**
   - Mirror the `TvShownClue` pattern (`PageTap::ShowClue` / `TakeClueOff`): any seated player can tap **"Show map on TV"** / **"Take map off TV"** on their phone to display a dark-glass + brass Living Atlas overlay on the TV for group planning.
   - Auto-dismiss when travel begins or when toggled off; never pin a permanent minimap over the 16:9 scene plate.
2. **Auto-Peek Journey Transition & Breadcrumb**
   - Replace the top-right TV label with a 1-line hierarchy pill (`Lantern Crossroads › Wayfarer's Rest`).
   - On `location_changed` (especially during 15–45s new-location scene-plate generation), display a brief animated `From • - - - -> To` Journey Peek card that dissolves smoothly once the new plate lands.
   - Emit a brief 2.5s `Map Updated · <Place> (Rumored)` corner toast when discoveries occur.
3. **Richer Phone Cartography & Discovery Polish**
   - Curved SVG Bézier routes styled by `EdgeState` (`solid` open, `dashed` rumored, `crimson/lock` blocked) + compass rose + circular photographic scene-plate medallions inside visited nodes.
   - Rumored (`?`) nodes, locked/blocked edge lock-reason callouts, pinned clues/notes/quest badges per node, and optional multiplayer **"Suggest to party"** action chip.

---

## Phase 3 — Beta (Saved for Later Exploration)

1. **Multi-Scale Drill-Down & Split-Party Pins**
   - One-tap scale switching between `Region` (overland) ↔ `Settlement / Dungeon` ↔ `Room`, with `group_locations: BTreeMap<String, String>` rendering distinct party-group pins when heroes split up.
2. **Amortized 1-Per-Region Illustrated Backdrop + SVG Fog-of-War Mask**
   - On entering a region, kick off one non-blocking background `imagegen` job for a label-free painterly top-down terrain backdrop (`map-region-<id>.png`).
   - Render it underneath the SVG vector graph with an SVG `<mask>` that punches radial reveal circles around `Visited` and `Seen` nodes — zero extra image cost or latency on every subsequent discovery.
3. **3D Tactical Battle & World Clock Integration**
   - Bind `PlaceNode::battle_level` (authored arena or biome-matched Free Roam preset) to `battle_session.rs` (`df-battle-host`) with crossed-swords status badges and post-combat aftermath (`Cleared` + optional `plate_dirty: true`).
   - Wire `PlaceEdge::travel_minutes` into `df-world` `WorldTime`, NPC schedules, and overland multi-hop road encounter hooks.

---

## Open Design Questions (For Later Exploration)

1. **Multiplayer map-tap consensus:** Immediate party move on tap vs. **"Suggest to party"** confirmation vs. individual split-group move?
2. **TV during new-location plate paint (15–45s):** Auto-show the Journey Map Peek (`From ---> To`) while the plate renders, or only show the map when explicitly pushed via **"Show map on TV"**?
3. **Cartographic visual direction:** Dark-glass + brass + circular photographic plate medallions (matching `theme.css`) vs. classic warm sepia/parchment fantasy map?
4. **Multi-hop fast travel:** Always arrive cleanly in one beat, or allow the Storyteller to interrupt long overland fast travel with road encounters?
5. **Free Roam scaling:** Auto-cluster into bounded 8–15 node regional hubs linked by border gates, or use an unbounded pan/zoom canvas?

---

## Implementation Spec — Phase 1B + Room Blueprint & Threshold Staging (`ALPHA-062`, `ALPHA-063`)

### 1. Canonical Room Contracts (`crates/df-table-host/src/world/atlas.rs`)
- Constants: `MAXIMUM_ZONES_PER_ROOM = 8`, `MAXIMUM_OCCUPANTS_PER_ROOM = 12`, `MAXIMUM_ROOM_STATE_CHANGES = 12`.
- Closed enum `ScreenPosition`: `Left | Center | Right | Foreground | Midground | Background` (`snake_case`).
- `RoomZone { id, name, screen_position, description }`.
- `RoomBlueprint { architecture, lighting, palette, entry_threshold, zones }` (emitted **once** on first arrival, write-once locked on `PlaceNode::room_blueprint`).
- `RoomOccupant { name, look, voice_gender, zone_id, activity }`.
- `PartyStaging` (`#[serde(tag = "kind", rename_all = "snake_case")]`):
  - `Threshold { entrance }` — default for voluntary arrivals.
  - `InZone { zone_id, posture }` — voluntary in-room positioning.
  - `ForcedEvent { description }` — Storyteller-authored involuntary world events (ambush, interception, teleport/abduction).
- `RoomState { party_staging, occupants, state_changes }` on `PlaceNode::room_state`, updated via compact `RoomStateDelta { party_staging, occupant_updates: Vec<OccupantDelta>, state_changes_added, plate_dirty }`.
- Methods on `WorldAtlas`: `needs_room_blueprint`, `install_room_blueprint` (write-once + mirrors `occupants` into `node.npcs`), `apply_room_state_delta`, `render_room_context_json`, `set_plate_has_layout`. Seed `lantern_crossroads` with a canonical starting `RoomBlueprint` + `Threshold` staging in `seed_free_roam()`.

### 2. Turn Loop & Balance of Authority (`narrative.rs`, `narrative/turn_loop.rs`, `seat/live_state.rs`)
- Hold `world_atlas: Mutex<WorldAtlas>` on `NarrativeDirector`, persisted in `LiveSessionCheckpoint::world_atlas`.
- Inject `atlas_context` + `current_room` into `build_turn_facts`.
- Extend strict `StorytellerTurn` schema with `spatial_update`, `discoveries`, `place_mutations`, `arrival_mode: ArrivalMode (none | voluntary | forced)`, `room_blueprint: Option<RoomBlueprint>`, and `room_state_delta: Option<RoomStateDelta>`.
- Compute `location_changed` from `SpatialApplyOutcome::moved` (canonical `place_id` equality).
- Deterministic Rust guard `enforce_arrival_staging(moved, arrival_mode, requested, entrance)`: preserves `ForcedEvent` 100% verbatim while clamping voluntary arrivals (`ArrivalMode::Voluntary`) to `PartyStaging::Threshold`; `should_defer_arrival_npc` returns `false` on `ArrivalMode::Forced` so ambushes/interceptions speak immediately.

### 3. Display-Plate Consistency & `$0` Backtracking (`narrative/scene_plate.rs`)
- `build_room_plate_prompt(place_name, blueprint, room_state, visual_beat, heroes, editing_base)` deterministically emits header, locked blueprint architecture/lighting/palette/zones, `PartyStaging`, anchored occupants, persistent `state_changes`, visual beat (bounded), seated heroes, and house closing (always preserved before truncation).
- Clean backtrack (`location_changed && cached_plate.is_some_and(|p| !p.dirty)` and PNG on disk): calls `restore_cached_plate` (`<100ms`, `$0`), restoring saved PNG + `<media>.layout.json` SAM3 layout and `node.room_state.occupants`.
- Dirty revisit / in-room beat: edits from `cached_plate.media` (`editing_base = true`); first arrival or roster-change: renders fresh (`editing_base = false`).
- Write back `atlas.record_plate(...)` on `record_ready` and `atlas.set_plate_has_layout(..., true)` on SAM3 scan completion.

### 4. Zero-Conflict Parallel Split (Ready for Dispatch Post-`v0.5.5`)
- **Subagent 1 (`df-table-host` core):** `world/atlas.rs`, `narrative.rs`, `narrative/turn_loop.rs`, `narrative/scene_plate.rs`, `seat/live_state.rs`, `seat/talk.rs`.
- **Subagent 2 (Phone Map + Travel):** `df-playground/src/pages/wire.rs`, `seat/wire.rs`, `pages/screens.rs`, `app/pages.rs`, `df-table-host/src/seat_pages.rs`, `seat/routes.rs`.


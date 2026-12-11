# Split-Party Gameplay Across Multiple Map Locations (`ALPHA-098`)

> **Status:** Design Blueprint (Approved for Phased Implementation)
> **Scope:** `df-table-host`, `df-playground`, `df-battle`
> **Related Docs:** [living-atlas-map.md](living-atlas-map.md), [remote-play.md](remote-play.md), [client-architecture.md](client-architecture.md)

This document audits every single-party assumption in `df-table-host` and `df-playground` and specifies an implementation-ready architecture for **split-party gameplay in a single DungeonFlux session** that preserves 16:9 living-room cinema, SAM3 anchored bubbles, `$0` cached plate switching, strict epistemic isolation, dramatic pacing across split clusters, cross-location world causality, and 100% backward compatibility with `live-state.json`.

---

## 1. Current Single-Party Bottlenecks (Code Audit)

Every subsystem below currently assumes all seated heroes share **one** `party_location`, **one** TV plate, **one** `PartyStaging`, **one** active `SeatAsk`, and **one** shared transcript:

### A. World & Atlas Layer (`crates/df-table-host/src/world/atlas.rs`)
1. **Single location scalar:** `WorldAtlas.party_location: String` stores one global `place_id` for all seats.
2. **Single-party queries & mutations:** `current_node()`, `current_node_mut()`, `render_room_context_json()`, `reachable_place_ids()`, `apply_spatial_update()`, `render_storyteller_context()`, and `project_for_player()` all read/write `self.party_location` directly.
3. **Single `PartyStaging` per room:** `RoomState.party_staging: PartyStaging` assumes all heroes in a room share one staging posture; it cannot track Hero A at the tavern bar while Hero B is at the threshold, or clean staging when two groups reunite.
4. **No seat roster fingerprint on `CachedPlate`:** `CachedPlate` records `{ media, anchor_media, has_layout, captured_turn, dirty }`, with no record of *which seats/heroes* were rendered into that plate. Re-entering a room with a different hero subset would falsely treat the cached plate as clean.
5. **No mover scope on `SpatialUpdate`:** `SpatialUpdate::MoveToKnown` and `DiscoverAndMove` implicitly move the entire party; there is no closed-schema field distinguishing `"actor alone"` vs. `"co-located group"` vs. `"named seats"`.
6. **Legacy `world::active_place_name` / `place_items` (`world/inventory.rs`, `world/store.rs`):** Read a single active place for shops, ground items, and search state.

### B. Narrative Turn Loop & Scene Plates (`crates/df-table-host/src/narrative/`)
7. **Global hero collection for imagegen:** `collect_seated_hero_visuals(app)` (`scene_plate.rs`) unconditionally collects **every seated hero** at the table and injects all of their reference sheets (`ref-*.png`) and descriptions into every plate prompt and SAM3 `build_identify_candidates`. If Kaelen is at Guild Office and Bob is at Market Lane, both would be rendered into both rooms.
8. **Single `DmLoopState` room context:** `DmLoopState` (`turn_loop.rs`) stores single scalars for `current_location`, `turns_since_last_plate`, `scene_npcs`, `last_camera_shot`, and `last_npc_speaker`. Switching between Group A and Group B overwrites the other group's cooldown/camera/NPC memory.
9. **Single-party `PlateSlot`:** `PlateSlot` (`scene_plate.rs`) holds one `ActivePlate { location, media, layout }` and one `last_plate_completed_at`. `trigger_clock_plate_refresh` always refreshes `atlas.party_location` with all seated heroes.
10. **Global `turn.party` in NPC epistemic pass:** `build_npc_epistemic_facts` filters `witnessed_beats` by `beat.place_id == context.current_place_id`, **but** iterates over the entire `context.party` slice (every seated hero) and tells the NPC that absent heroes are standing right there in `visible_party`.
11. **Global party `Ask` overwrite on every turn:** `apply_storyteller_turn` calls `talk.ask(seat_ids, asking)` passing **all seated `seat_ids`**. If Group A takes a turn, Group B's open prompt/cards are wiped and replaced with Group A's room prompt (and vice versa). Same in `recover_from_turn_failure` and `handle_seat_left`.
12. **Strict FIFO inbox without group fairness:** `SeatTalk::take_line` (`seat/talk.rs`) takes the globally oldest inbox entry by `at_ms`. Two fast-typing players in Group A can starve Group B indefinitely.

### C. Seats, Transcript, Phone Pages & Travel (`crates/df-table-host/src/seat/` & `seat_pages.rs`)
13. **Global unpartitioned `heard` transcript:** `SeatTalk.heard: VecDeque<Heard>` has no `place_id` or `audience_seats`. Every seat's `SeatStory.lines` receives every line from every room, and `story_of` sets `place` from `world::active_place_name` and `plate` from the single TV `scene_backdrop()`.
14. **Global `Talk to` and `Shop` projection (`seat_pages.rs`):**
    - `live_scene_people(state)` reads `atlas.current_node()`, reads SAM3 regions from the **shared TV backdrop**, and appends **all** `seated_heroes(state)`. An off-spotlight player at Guild Office would see Market Lane's NPCs and Market Lane's teammates in their `"Talk to"` picker.
    - `resolve_listener(state, target)` and `bag_act` Give/Sell validate against the global scene, allowing a hero in Room A to hand an item to or speak to an NPC in Room B.
    - `atlas_places_and_edges` calls `atlas.project_for_player()` using `party_location`, so every phone sees `"You are here"` at the same node.
15. **Global travel validation (`seat/routes.rs`):** `travel_to_place` validates reachability from `atlas.project_for_player()` (`party_location`) instead of `caller.seat()`'s location, and submits travel with no `TravelScope` (solo vs. group).
16. **Single-location checkpoint (`seat/live_state.rs`):** `LiveSessionCheckpoint` persists one `current_location`, one `active_ask_*` / `active_cards`, one `heard` list, and one `active_plate_media`.
17. **All-or-nothing battle launch (`battle_session.rs`):** `BattleSession::launch_battle` maps all seated heroes into `seat_actors` simultaneously regardless of which map node each seat currently occupies.

### D. Shared TV & Phone Frontend (`crates/df-playground/src/`)
18. **Single TV stage, backdrop, camera & `PlateFit`:** `SceneOverlay`, `TvHandles`, `plate_fit.rs` (`STAGE_FRAME`, `COVER_TOLERANCE_PERCENT = 28.0`), and `view/seats.rs` (`hero_card`) assume a single full-stage coordinate space with no location badges or spotlight/elsewhere indicator.
19. **Phone Map (`pages/wire.rs`, `pages/screens.rs`, `phone_kit/draw/page.rs`):** `MapPlace` has only `here: bool` and `reachable: bool`; `MapNode` has no teammate avatar pins or `"Regroup with <Hero>"` action.

---

## 2. TV Presentation Modality (Recommended: Option C Hybrid)

Because DungeonFlux is designed for **16:9 living-room TV cinema** (`1536x1024` 3:2 live-action plates, SAM3 face-avoiding speech bubbles, camera zoom-to-speaker, and ElevenLabs TTS):

- **Why 50/50 Split-Screen Fails:** Splitting a 16:9 TV into two `8:9` portrait halves creates a `68.75%` aspect-ratio mismatch (`> COVER_TOLERANCE_PERCENT = 28%`), collapsing both halves into letterboxed `Fit::Contain` (~33% usable TV area), breaking `STAGE_FRAME` / `BubbleLayout` / single-speaker TTS, and failing completely at 3+ split groups.
- **Recommended Modality — Hybrid Full-Bleed Cinema Spotlight Intercuts + Compact `"Elsewhere"` Mini-Plate Ribbon:**
  1. **Full-Bleed 16:9 Spotlight Stage (100%):** Keeps `.tv-stage`, `PlateFit`, SAM3 anchored bubbles, and camera zoom completely intact for the active location cluster.
  2. **Top-Right Spotlight Pill (`Part::TvStory`):** Shows `Adventure Title` + **`Spotlight: Market Lane · Bob, Rihanna`** when split (collapsing to just `Market Lane` when reunited).
  3. **Compact `"Elsewhere"` Mini-Plate Ribbon (`Part::TvElsewhere`, auto-dodged via `KEEP_OUT`):**
     - Only rendered when `groups.len() > 1` (invisible when the party is together).
     - Displays up to 3 compact glass cards (`~160x90px` 16:9 thumbnail of each off-spotlight group's `CachedPlate.media` — **`$0`** extra render — overlaid with place name, tiny hero portrait dots, and a pulsing gold `"Ready"` / `"Acting..."` indicator when that cluster has queued input!).
     - Scales gracefully to 2–6 split groups.
  4. **Party Strip Location Tags (`view/seats.rs`):** When split, each hero card in `.tv-party` displays a subtle location pill (e.g., `Guild Office`) and softly dims off-spotlight cards (`party-card-elsewhere`).
  5. **Meanwhile Transition Chip:** On spotlight cutaways (especially `Cliffhanger`), crossfade via `plate_fade.rs` (`<100ms`, `$0`) with a crisp `"Meanwhile · <NextPlace>"` banner.

---

## 3. World Model & Data Architecture (`WorldAtlas` + `RoomState` + `LiveSessionCheckpoint`)

### A. Per-Seat Locations in `WorldAtlas` (`crates/df-table-host/src/world/atlas.rs`)
Extend `WorldAtlas` with backward-compatible `#[serde(default)]` fields so existing `live-state.json` saves deserialize cleanly with zero migration scripts:

```rust
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct WorldAtlas {
    pub active_region_id: String,
    #[serde(default)]
    pub regions: BTreeMap<String, RegionAtlas>,
    /// Legacy single-party location; ALWAYS synchronized with `spotlight_place_id`.
    pub party_location: String,
    /// Authoritative seat -> canonical `place_id` map (`ALPHA-098`).
    /// Any seated player absent from this map defaults to `party_location`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub seat_places: BTreeMap<u64, String>,
    /// Place currently commanding the shared TV spotlight. Mirrors `party_location`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spotlight_place_id: Option<String>,
}
```

Core helpers: `ensure_seats_placed`, `spotlight_place_id`, `set_spotlight`, `place_of_seat`, `seats_at`, `party_groups` (`Vec<LocationCluster>`), `is_party_split`, and `shortest_path_hops(from, to) -> Option<(u32, u32)>` (BFS over `EdgeState::Open`).

### B. Per-Hero Staging & Roster-Aware `CachedPlate`
1. **`RoomState`:** Keep `party_staging: PartyStaging` for compatibility and add `seat_staging: BTreeMap<u64, PartyStaging>`. `build_room_plate_prompt` receives ONLY the heroes in `seats_at(target_place_id)` via `collect_seated_hero_visuals_for_seats(app, &group_seats)`.
2. **`CachedPlate` Roster Fingerprint:** Add `#[serde(default, skip_serializing_if = "Vec::is_empty")] pub rendered_seats: Vec<u64>`:
   - **Spotlight intercut between steady split clusters:** `rendered_seats == group_seats` → **`$0` / `<100ms` instant restore!**
   - **Split or Reunion event:** Roster mismatch automatically triggers a fresh continuity render using `anchor_media` as the base so the exact present heroes appear in consistent room architecture.

### C. Closed-Schema Split Detection & Automatic Reunion (Zero Keyword Matching)
1. **Phone Map Travel (`SeatAction::Travel`):** Add `TravelScope { GroupHere, Solo }`:
   - Alone at node: `"Go here"` (`Solo`).
   - With teammates at node: `"Go together"` (`GroupHere`) + `"Go alone (Split up)"` (`Solo`).
   - Teammates waiting at reachable destination: primary CTA `"Regroup with <Hero>"`.
2. **Natural-Language Split via Storyteller Schema (`SpatialUpdate`):** Add closed-schema `MovementScope { GroupHere, ActorOnly, Seats { seats: Vec<u64> } }` validated in `parse_turn_response` against active seats.
   - Deterministic Rust guard verifies every seat in `Seats` currently occupies `actor_place_id` (preventing accidental cross-map teleports unless `ArrivalMode::Forced`).
   - `SpatialApplyOutcome` reports `moved_seats`, `did_split`, `reunited_with`, and `spotlight_changed`.
   - **Automatic Seamless Reunion:** When `reunited_with` is non-empty, `seat_places` places all heroes at `to_place_id`, `party_groups` collapses them into one cluster, `CachedPlate.rendered_seats` triggers a clean reunion plate, and `SeatTalk::ask` resumes issuing one shared group ask.

### D. Backward-Compatible `LiveSessionCheckpoint` (`crates/df-table-host/src/seat/live_state.rs`)
Add `#[serde(default)] place_states: BTreeMap<String, PersistedPlaceState>` (holding per-place `turns_since_last_plate`, `last_camera_shot`, `active_ask_prompt`, `active_ask_note`, `active_cards`) and `place_id: Option<String>` on `PersistedHeardLine`. On restart, `restore_live_session` iterates `atlas.party_groups(&seat_ids)` and restores each cluster's own `Asking`.

---

## 4. Epistemic Isolation, Private Channels & Anti-Spoilers

### A. Zero NPC Mind-Reading Across Rooms (`turn_loop.rs`)
- `NpcEpistemicContext` filters `present_party` strictly to `atlas.seats_at(&active_place_id, &seat_ids)` (never leaking absent teammates into `visible_party`).
- Retain `12` `WitnessedBeat`s **per place** (bounded to `<= 8` active places = max 96 beats) so chatter in Cluster A cannot evict Cluster B's room memory.
- `build_turn_facts` passes `acting_group` (`place_id`, `place_name`, `seats`, `heroes`) and compact `other_groups`, scoped to `actor_place_id`, with an explicit Storyteller rule forbidding cross-room mind-reading unless physically bridged by a `WorldRipple`, message, or reunion.

### B. Phone Transcript & Privacy Modes (`SeatTalk` + `SeatStory`)
Upgrade `Heard` with `place_id: Option<String>` and `audience_seats: Option<Vec<u64>>`:
- **Living-Room Cinema Mode (`DF_SPLIT_PRIVACY_MODE=cinema`, default):** Everyone watches the shared TV spotlight intercuts together; each phone's Talk tab shows its own room thread cleanly by default with an `"Elsewhere"` filter chip.
- **Remote / Spoiler-Safe Mode (`DF_SPLIT_PRIVACY_MODE=isolated`, per `remote-play.md`):** Server filters `story_lines_for_seat` before serialization so a seat only receives global/own-room/audience-allowed beats, and `SeatStory.place`/`plate` always come from `atlas.node(seat_place_id)`.

### C. Per-Seat Phone Isolation (`seat_pages.rs` + `seat/routes.rs`)
- `live_scene_people`, `scene_ids`, `listener_ids`, `resolve_listener`, `bag_act` Give/Sell, and `world::place_items_at` all scope strictly to `atlas.place_of_seat(seat)`.
- SAM3 regions from the shared TV backdrop merge ONLY when `seat_place_id == atlas.spotlight_place_id()` AND the backdrop matches that place.
- `atlas.project_for_seat(seat)` computes per-phone `here`, `reachable`, `spotlight`, and `heroes_here: Vec<MapHeroPin>` (rendered as orbiting circular portrait pins on `Block::Map`).

---

## 5. Turn Pacing, Location Clusters, Cinema-Beat Cutaways & `WorldRipple` Causality

### A. Location-Cluster Turns (Recommended Over Per-Character Turns)
The fundamental scheduling unit is a **Location Cluster** (`LocationCluster { place_id, seats: Vec<u64> }`), **not** individual seats:
- Prevents artificial fragmentation inside a shared room (e.g., Bob & Rihanna haggling in Market Lane aren't interrupted mid-sentence by strict `Bob -> Kaelen -> Rihanna` ping-pong).
- Matches `SeatTalk`'s native concurrent group asks (`parties: BTreeMap<u64, Vec<u64>>`).

| Split Topology | Clusters | Cluster Beat Budget | Gameplay Dynamic |
| :--- | :--- | :--- | :--- |
| **2 + 1** | `size 2`, `size 1` | Duo: soft-cut 1–2, hard cap **3**; Solo: soft-cut 1, hard cap **2** | Classic A-plot / B-plot heist dynamic (duo runs interference while solo scout sneaks). |
| **3 + 1** | `size 3`, `size 1` | Trio: hard cap **3**; Solo: hard cap **2** | Balanced screen time; lone scout never waits `> 3` beats (`<= 45s`). |
| **2 + 2** | `size 2`, `size 2` | Symmetric: soft-cut 1–2, hard cap **3** each | Twin parallel storylines alternating like a TV drama. |
| **1 + 1 + 1** | 3 solos | Tight thriller pacing: soft-cut **1**, hard cap **2**, longest-waiting first | Snappy ensemble montage; nobody sits idle across two full scenes. |
| **2 + 1 + 1** | `2`, `1`, `1` | Duo cap **2–3**, solos cap **1–2**, longest-waiting rotation | Fast 3-way split without whiplash. |

- **Always-Open Pre-Queueing (Zero Dead Air):** Off-spotlight clusters are NEVER locked out of their phones. They hold their own live room `SeatAsk`, can submit anytime (`"Queued — cutting to Guild Office next!"`, pulsing their `"Elsewhere"` mini-plate gold), and fire immediately on cutaway with zero awkward wait. If the spotlight cluster is idle, any off-spotlight submission cuts **immediately** (`0`-beat wait).
- **Within-Cluster Fairness:** Inside a multi-hero cluster `[Bob, Rihanna]`, simultaneous inputs break ties in favor of `seat != last_actor_seat_in_cluster` so partners naturally alternate without extra TV cuts.

### B. Hybrid Cinema-Beat / Cliffhanger Cutaway Scheduler (`SpotlightScheduler`)
Add a closed-schema `CutawayCue` enum to `StorytellerTurn` (zero keyword matching; ignored when not split):

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CutawayCue {
    /// Mid-exchange or rapid follow-up expected; keep camera here if within beat budget.
    #[default]
    Hold,
    /// Clean pause in the current room (NPC finished answering, travel arrived, search concluded).
    NaturalBeat,
    /// High-tension hook (locked chest clicks open, footsteps outside, failed stealth, reveal) —
    /// ideal cinematic "Meanwhile..." cut!
    Cliffhanger,
    /// Imminent peril or combat eruption; resolve immediate threat first.
    Urgent,
}
```

**Deterministic Rust Decision Order (`choose_next_cluster`):**
1. **No waiting off-spotlight cluster** → stay on active cluster.
2. **Active cluster has no queued input (idle)** → cut **immediately** to longest-waiting cluster.
3. **Priority escalation** (`CombatStart` / `WorldRipple` Crisis in a waiting cluster) → cut next turn (or alternate 1:1 if both `Urgent`).
4. **Hard Fairness Ceiling** (`beats_on_spotlight >= cluster_max_beats` — `2` solo / `3` group — OR oldest waiting entry `>= 45s`) → **force cut** to longest-waiting cluster (overrides `Hold` & `Urgent`).
5. **Cinematic Soft Cut** (`beats_on_spotlight >= min_beats` AND `last_cutaway_cue in { NaturalBeat, Cliffhanger }`) → smooth `"Meanwhile..."` cut to longest-waiting cluster (`<100ms`, `$0` cached plate swap).
6. **Otherwise** → stay on active cluster (favoring a teammate who did not act last beat).

**Environment-Configurable Policy (`SplitPacingPolicy::from_environment()`):**

| Env Var | Default | Purpose |
| :--- | :---: | :--- |
| `DF_SPLIT_MIN_BEATS` | `1` | Minimum beats before a `NaturalBeat` / `Cliffhanger` soft cut. |
| `DF_SPLIT_SOLO_MAX_BEATS` | `2` | Hard beat cap for a 1-hero cluster when another cluster is waiting. |
| `DF_SPLIT_GROUP_MAX_BEATS` | `3` | Hard beat cap for a 2+ hero cluster when another cluster is waiting. |
| `DF_SPLIT_MAX_WAIT_SECS` | `45` | Wall-clock anti-starvation ceiling before forcing a cutaway. |
| `DF_SPLIT_PRIVACY_MODE` | `"cinema"` | `"cinema"` (living-room shared TV) or `"isolated"` (strict remote anti-spoiler). |

### C. Cross-Location Causality (`WorldRipple`)
Optional closed-schema `world_ripple: Option<WorldRipple>` on `StorytellerTurn` (zero extra LLM or imagegen calls!):

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RippleSense { Sound, Sight, Tremor, Alarm, Signal }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RippleReach { Adjacent, Nearby, RegionWide }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RippleUrgency { Ambient, Dramatic, Crisis }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorldRipple {
    pub sense: RippleSense,
    pub reach: RippleReach,
    pub urgency: RippleUrgency,
    /// Sensory-only description perceived from afar (never leaks unseen private dialogue).
    pub description: String,
}
```

- **Deterministic Graph Propagation (`WorldAtlas::propagate_ripple`):**
  - `Adjacent` = 1 hop, `Nearby` = 2 hops, `RegionWide` = all non-`Hidden` nodes in active region.
  - `Hidden` edges never transmit `Sight` (and block `Sound` unless `Tremor`/`Alarm`).
  - `Sight` crosses open streets/roads/alleys/portals/open doors; blocked by locked/blocked doors.
  - `Sound`, `Alarm`, `Tremor` cross locked doors/stairs (1 hop = clear, 2 hops = faint/distant).
  - Reverse `PlaceEdge.compass` automatically adds spatial direction (e.g., *"From the north (Market Lane), a sharp brass alarm bell tolls three times!"*).
- **Epistemic Soundness & Instant 1-Tap Convergence:**
  - Appends the formatted sensory cue as a `WitnessedBeat` into each affected destination room so NPCs in Room B react legitimately without ever seeing Room A's transcript.
  - Delivers an immediate `SeatTalk::note` to seats in affected rooms; on `RippleUrgency::Crisis` with a reachable origin, automatically surfaces a 1-tap **"Rush toward `<OriginPlace>`"** convergence CTA!

### D. Cost Guardrails & Split-Party Combat
- **Zero Cost Multiplier:** Intercuts reuse `CachedPlate` (`$0`, `<100ms`); 60s wall-clock plate refreshes run **only** on `spotlight_place_id`; `PlateSlot` keeps 1 in-flight render job per session (allowing an already-paid background render to finish silently into `atlas.record_plate` + SAM3 scan without clobbering a new spotlight's TV backdrop); `collect_seated_hero_visuals_for_seats` sends only present hero reference sheets.
- **Distance-Based Split Combat (`battle_session.rs`):** On combat start at `battle_place_id`, `hops == 0` heroes spawn on Round 1; `hops >= 1` teammates receive a `PendingReinforcement` choice (**"Sprint to reinforce!"** arriving on Round `1 + hops.clamp(1, 4)` vs. **"Stay at `<Place>`"** watching safely), and unreachable locked-off teammates clearly see `"Blocked by <lock_reason>"`.

---

## 6. Phased Delivery Roadmap & Test Matrix

### Phase 1 — Core Split-Party Engine, Location-Cluster Scheduler, `WorldRipple` & Cost Guardrails
- `world/atlas.rs`: `seat_places`, `spotlight_place_id`, `CachedPlate.rendered_seats`, `RoomState.seat_staging`, `MovementScope`, `LocationCluster`, `shortest_path_hops`, `WorldRipple` + `propagate_ripple`.
- `narrative/scene_plate.rs`: `collect_seated_hero_visuals_for_seats`, background `PlateSlot` completion without spotlight clobbering, `rendered_seats` recording.
- `narrative/turn_loop.rs` & `narrative.rs`: Per-place `DmLoopState` maps, `CutawayCue`, `SplitPacingPolicy`, `SpotlightScheduler`, within-cluster tie-breaking, instant `$0` intercuts, `present_party` epistemic scoping, per-place `WitnessedBeat` ring buffers, `WorldRipple` delivery, per-cluster `talk.ask`.
- `seat/talk.rs` & `seat/live_state.rs`: `Heard.place_id` / `audience_seats`, `take_line_fair`, `PersistedPlaceState`, per-cluster restart restore.

### Phase 2 — Per-Seat Phone Isolation, Hero Map Pins & `"Elsewhere"` TV Ribbon
- `seat_pages.rs` & `seat/routes.rs`: Per-seat `live_scene_people`, `resolve_listener`, `bag_act`, `world::place_items_at`, `story_of` (`SplitPrivacy` filtering), `SeatAction::Travel { scope }`, `project_for_seat`.
- `df-playground`: `MapHeroPin` orbiting pins + `"Go together"` / `"Go alone"` / `"Regroup with <Hero>"` buttons; `Part::TvElsewhere` compact cached mini-plate ribbon (added to `bubble_layout.rs` `KEEP_OUT`); `PartyLook` location badges.

### Phase 3 — Remote Spoiler-Safe Audio, On-Demand TV Atlas & Split-Party Combat
- `battle_session.rs` + `df-battle-host`: Distance-based `PendingReinforcement` arrival countdown & dynamic arena spawn.
- `speech.rs`: Per-seat audio routing (`Target::Seat(u64)`) for `SplitPrivacy::Isolated` remote play.
- `Part::TvMap` (`living-atlas-map.md` Phase 2): Shared TV Living Atlas displaying live party pins across the region.

### Required Verification Matrix
- **Atlas unit tests:** Backward-compat legacy `WorldAtlas` deserialize; `ActorOnly` split vs `GroupHere`; cross-room move refusal; automatic reunion (`reunited_with`); `shortest_path_hops`; `propagate_ripple` (`Sound` passes locked door, `Sight` blocked, reverse compass attached); `project_for_seat` fog-of-war.
- **Narrative & Pacing unit tests:** `collect_seated_hero_visuals_for_seats`; `CachedPlate.rendered_seats` `$0` intercut hit vs split/reunion re-render; `build_npc_epistemic_facts` omits absent heroes; `SpotlightScheduler` (`Cliffhanger` soft-cut, hard cap `2` solo / `3` group, `45s` max-wait anti-starvation, idle immediate cut, 3-solo rotation, within-cluster tie-breaker); background plate completion doesn't clobber new spotlight; clock refresh runs only for spotlight.
- **Seat & Phone unit tests:** Concurrent independent group asks; `SplitPrivacy::Isolated` server-side filtering; cross-room `resolve_listener` & Give/Sell refusal; `LiveSessionCheckpoint` split round-trip; `Part::TvElsewhere` `KEEP_OUT` bubble clearance; `MapNode` hero pins & travel scopes.
- **Live E2E:** 2 phones + 1 TV split (`"Go alone"`), verify `"Elsewhere"` pill, isolated `"Talk to"` lists, zero cross-room NPC leak, `<100ms` `$0` intercuts, `WorldRipple` sensory cue + 1-tap `"Regroup"`, and automatic reunion plate.

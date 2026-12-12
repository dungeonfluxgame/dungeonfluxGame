# Narrative Engine v2 — Unified Story, World & Fact-Memory Architecture

Date: 2026-12-12  
Status: Proposed Architecture & Phased Implementation Plan (Research-Backed)  
Supersedes fragmented live paths across:
- [narrative-engine.md](narrative-engine.md) (v1 checkpoint outline + v2 blueprint addendum)
- [free-roam-story-spine-architecture.md](free-roam-story-spine-architecture.md) (Engine A sidecar spine)
- [story-memory.md](story-memory.md) (unwired PostgreSQL memory design)

Preserves all invariants from [long-horizon-state.md](long-horizon-state.md), [runtime-directors.md](runtime-directors.md), [interaction-engine.md](interaction-engine.md), [persona-voice-and-world-bible.md](persona-voice-and-world-bible.md), [narrative-to-battle-architecture.md](narrative-to-battle-architecture.md), and `AGENTS.md` (SRD 5.2.1 only, zero WotC Product Identity, no keyword/string-matching gameplay decisions, swappable external ports, zero PostgreSQL required in `Profile::Development`).

---

## 1. Executive Summary & Design Goals

Today, DungeonFlux has **three separate, disconnected narrative & memory systems**:
1. **Engine A (Live Production Loop):** `df-table-host/src/narrative/{turn_loop.rs, story_spine.rs}` + `WorldAtlas` + JSON sidecars (`story-spine.json`, `live-state.json`, `clues-state.json`). Drives real play, but drops ~70% of the plotted story on start, uses a bloated 29-field monolithic prompt, leaks secrets on fallback/late-arriving NPCs, and forgets facts via small FIFO windows.
2. **Engine B (Persona Story Engine):** `df-table-host/src/persona/{story*.rs, line*.rs, world_experience.rs, handles.rs, reveal.rs}` + `WorldDocument`/`MemoryBook`. Generates rich two-pass `story.json` in the lobby and drives the shell dev runner (`market-thread.sh`), but none of its runtime judges, `df-world` ticks, voice packs, or secret/authority gates run in live play.
3. **System 3 (Core Domain & PG Memory Crates):** `df-narrative` (5/7 checkpoint modules), `df-knowledge` (0 live host callers), `df-world` (0 Engine A callers), and `df-persistence::StoryMemoryDb` (pgvector HNSW + FTS + entity GIN + supersession + `entity_dossiers`, migrated in `df-hosted` with **0 production callers**).

**Narrative Engine v2 consolidates all three into ONE single, tight engine** engineered around four hard principles:

1. **One Engine, Zero Split-Brain:** Lobby world/story generation, Free Roam, Story Mode, Battle aftermath, Scene Plates, and Pause/Resume/Rewind saves all read and write **one canonical World & Fact Graph** owned by one `NarrativeDirector`.
2. **Zero Uncommitted Canon ("Remember Everything It Generates"):** Modeled on **Bi-Temporal Temporal Knowledge Graphs (Zep / Graphiti)**. Every generated faction, place, exit, room detail, NPC, physical trait, voice profile, price, rumor, secret, promise, wound, and event is stored as an immutable, entity-linked, bi-temporal fact (`valid_from_world_min`, `valid_until_world_min`, `created_turn`, `supersedes_id`, `witness_ids`, `visibility`). Old truths are **superseded, never overwritten or silently FIFO-deleted**.
3. **Fail-Closed Canon & Epistemic Firewall (Zero Mistakes):** Deterministic Rust invariants + targeted fast semantic verification stay active on **every attempt** (never disabled on retries). NPCs know *only* what they witnessed, were told, or hold as explicit beliefs/secrets — and Pass 1 emits an NPC *beat intent* rather than an overwritten draft line, eliminating Pass-1/Pass-2 contradictions and omniscient fallback leaks.
4. **Interesting, Plausible Fantasy Worlds (Grounded Wonder):** Kills the hardcoded `"Lantern Crossroads"` Free Roam start. Combines **WWN-style Competing Factions (2–3)**, **Dungeon World Fronts (Grim Portents advancing off-screen via `df-world`)**, **Blades-in-the-Dark Clocks (`4/6/8` segments)**, and the **"Weird-but-Consistent" rule**: fantasy does not need mundane realism, it needs *distinctive wonder* (1 wonder + 1 local norm + 1 human tension per region/site) that stays **100% internally consistent** once invented.

---

## 2. Verified Current-State Defects Eliminated by v2

Every defect below was verified in the live codebase before writing this plan:

| # | Severity | Current Defect | Exact Source |
|---|---|---|---|
| 1 | **P0 Data Loss** | `PauseSave` in Free Roam swallows `Err(NothingToContinue)` and still calls `live_state::clear_checkpoint()`, deleting `story-spine.json`, `live-state.json`, and `clues-state.json`. `SavedAdventure` never persists `StorySpineState`, `WorldAtlas`, `witnessed_beats`, `story_leads`, or clues. | `seat/routes.rs:3036-3043`, `seat/saves.rs:197-223,778` |
| 2 | **P0 Lossy Bridge** | `StorySpineState::from_plotted_story` & `atlas_from_story` discard `evidence` DAG, `secrets`/`reveal_conditions`, `backstories`, `bonds`, `encounters`, `surprises`, `ways[].stages`, `scenes[].danger/music`, `closing_questions[1..]`; place all NPCs in Scene 1; seed `DmSessionSeed.scene_npcs = []`. | `narrative/story_spine.rs:1474-1572`, `narrative.rs:1243,1523-1618` |
| 3 | **P0 Epistemic Leak** | Pass-2 NPC failure falls back to Pass-1's omniscient Storyteller line. `WitnessedBeat` has no `present_npcs` witness list (late-arriving NPCs hear earlier private room talk) and is a global 24-beat FIFO (8 turns in Room B wipes Room A). | `turn_loop.rs:85,3267-3275,3440-3443,4854-4894`, `live_state.rs:327-333` |
| 4 | **P0 Spoiler & Guard Bypass** | `campaign_spine_dm_only` is injected with zero withhold rule in `STORYTELLER_TURN_INSTRUCTION`. Attempt 2 sets `obstacle_guard` and `spine_guard` to `None`, silently accepting repeated dead-NPC resurrections or stalls. `detect_dead_npc_contradiction` misses `npc_speech.speaker` and `occupant_updates`. | `turn_loop.rs:141-298,2314-2318,3774-3779`, `story_spine.rs:1751-1787` |
| 5 | **P1 Split-Brain Dialogue** | Pass 1 writes narration, action cards, and clue updates assuming Pass 1's `npc_speech.line`; Pass 2 overwrites `npc.line` *without* seeing Pass 1's `narration`. Pass-2 NPCs don't receive their own `NpcCanonEntry` (`role`, `attitude`, `promises`, `key_fact`), and NPC-to-NPC exchange targets get `npc_knows = []`. | `turn_loop.rs:3374-3393,4854-4905,6000-6008` |
| 6 | **P1 Amnesia & Overwrites** | Zero semantic/FTS recall (`StoryMemoryDb` unwired). `NpcCanonEntry.key_fact` overwrites a single 140-char string. `story_leads` hides leads 1..52 behind newest 12. `recent_transcript` = 16 raw lines (~4–5 turns). `hero_visual_conditions`, `npc_voice_aliases`, and `speaker_aliases` are RAM-only. `PartyHeroSnapshot.level` hardcoded to `1`, omitting stats/skills/inventory. | `story_spine.rs:1972-1975`, `turn_loop.rs:79,94,1792-1794,2160,2245-2299` |
| 7 | **P1 Static/Generic World** | Free Roam always starts at hardcoded `"Lantern Crossroads"` ignoring `StoryBrief`. No factions, no Fronts, no off-screen `df-world` simulation in Free Roam. `PacingGuard` bypassed by renaming `active_obstacle_key`. Arc 2 rollover plotted blind to Arc 1's chronicle/NPCs/deaths. Story Mode has no epilogue in Engine A. | `narrative.rs:1040-1044,1655-1709`, `turn_loop.rs:4513,4560-4610`, `story_spine.rs:929-996` |
| 8 | **P1 Parity & Continuity Bugs** | Post-roll beat drops `magic_action`, `spatial_update`, `room_blueprint`, `pacing.advance()`, `arc_rollover` and leaks raw dice/DC `roll_summary` to Pass-2 NPCs. Failed `apply_spatial_update` silently drops all discoveries/mutations. `RoomBlueprint` cannot append newly revealed features. `scene_plate` leaks stale `story.json` into Free Roam SAM3 and hardcodes `MediumEnsemble` on cast sheets. Two-pass `check_spine` skips Pass-1 `secrets`. | `turn_loop.rs:4286-4300,5414-5618`, `scene_plate.rs:1616,2655,3624-3647`, `persona/story.rs:1919-1980` |

---

## 3. Target Architecture & Cycle-Free Crate Boundaries

All verified against every `Cargo.toml` in the workspace — **zero dependency cycles**, **zero PostgreSQL required in local dev**, **zero breaking wire changes** to `df-playground` or `df-battle-host`.

```mermaid
flowchart TD
    subgraph Client["Thin Clients (Untouched Wire Contracts)"]
        PG["df-playground (Phone & TV WASM)"]
        BH["df-battle-host (3D Tactical Battle)"]
    end

    subgraph Host["df-table-host (Single Runtime Owner)"]
        ND["NarrativeDirector (v2)"]
        WF["World & Story Forge (2-Pass)"]
        TL["Tight 3-Stage Turn Pipeline"]
        SP["ScenePlate + Audio + Battle Handoff"]
        SV["Unified Save/Resume/Rewind"]
    end

    subgraph Pure["Pure Deterministic Crates (Native + WASM-Safe)"]
        DFN["df-narrative\nStory Blueprint, World Charter,\nFactions/Fronts/Clocks, Pacing,\nCoherence & Canon Gate"]
        DFK["df-knowledge\nEntity/Fact Graph, Beliefs/Secrets,\nStoryMemoryStore & EmbeddingPort traits,\nEpistemic Projection & Hybrid RRF"]
        DFW["df-world\nLogicalTime, Due Events,\nNPC Schedules, Env Deltas"]
    end

    subgraph Adapters["Swappable Edge Adapters (Config-Selected)"]
        JSON["JsonStoryMemoryStore\n(Local Dev: zero PG, BM25 + graph)"]
        PGDB["df-persistence::StoryMemoryDb\n(Hosted PG: pgvector + FTS + RLS)"]
        EMB["df-providers::NativeEmbeddingProvider\n/ NoopEmbeddingProvider"]
        TXT["df-ai::TextRuntime\n(Pass 1 Director, Pass 2 NPC, Verifier)"]
    end

    PG <--> ND
    BH <--> ND
    ND --> WF
    ND --> TL
    ND --> SP
    ND --> SV

    WF --> DFN
    TL --> DFN
    TL --> DFK
    TL --> DFW
    TL --> TXT

    DFN --> DFK
    DFN --> DFW
    DFK -.port.-> JSON
    DFK -.port.-> PGDB
    DFK -.port.-> EMB
    PGDB --> DFK
```

### Exact Crate Dependency Edges
- **`df-knowledge`** depends on: `df-types`, `df-model`, `serde`, `serde_json`. Owns pure Fact/Entity/Belief/Witness types, `StoryMemoryStore` port, `EmbeddingPort` port, local `InMemoryFactIndex` (BM25 + entity graph + salience + optional cosine), and audience-before-ranking `retrieve_context()`.
- **`df-world`** depends on: `df-model`. Owns `LogicalTime`, due scheduled events, NPC schedule advancement, and environmental deltas.
- **`df-narrative`** depends on: `df-content`, `df-model`, `df-types`, `df-knowledge`, `df-world`, `df-experience`, `serde`, `serde_json`. Owns the unified `WorldCharter`, `StoryBlueprint`, `Faction`, `Front`, `NarrativeClock`, `StoryRuntimeState`, `WorldClock`, `validate_story_coherence`, `CanonGate` (deterministic contradiction/retcon/clock checks), and `CombatEventDigest`.
- **`df-persistence`** adds dep on `df-knowledge` (cycle-free) and implements `StoryMemoryStore for StoryMemoryDb` over `df_story.{story_memory, memory_recalls, entity_dossiers}`.
- **`df-providers`** implements `EmbeddingPort for NativeEmbeddingProvider` (OpenAI `text-embedding-3-small`, 1536 dims) alongside `NoopEmbeddingProvider`.
- **`df-table-host`** adds deps on `df-knowledge` + optional native `df-persistence`. Selects `PostgresStoryMemoryStore` when hosted DB URL is configured, else `JsonStoryMemoryStore` (`<players_dir>/story-memory.json`).
- **Dev compatibility:** `persona/story*.rs` routes remain gated behind `#[cfg(feature = "dev-surfaces")]` as thin adapters over `df-narrative` while `market-thread.sh` is migrated, then retired cleanly.

---

## 4. Core Subsystem 1: Bi-Temporal Fact, Entity & Epistemic Memory Graph

### 4.1 Unifying the 5 Fragmented Models into One Canonical Entity & Fact Graph
Today, NPCs and places are fragmented across `AtlasNpc`, `RoomOccupant`, `DmLoopState::scene_npcs`, `NpcCanonEntry`, and `StoryCharacter`/`PersonaState`. In v2, **every persistent thing has ONE stable `EntityId` (`entity_slug`)** and ONE canonical `EntityCard` inside the World Graph:

```rust
pub enum EntityKind { Hero, Npc, Place, Faction, Item, Lead, Front, Clock }

pub struct EntityCard {
    pub id: EntityId,                     // e.g. "npc:orrin_pike", "place:salt_lantern_pier"
    pub kind: EntityKind,
    pub display_name: String,
    pub aliases: Vec<String>,             // Handles renames cleanly across TTS/SAM3/transcripts!
    pub status: EntityStatus,             // Alive|Dead|Captured|Rescued|Fled|Missing|Active|Destroyed|Resolved
    pub location_id: Option<EntityId>,    // Single authoritative location (no more split place tracking!)
    pub faction_id: Option<EntityId>,
    pub summary: String,                  // Concise identity/role (immutable core)
    pub look: Option<String>,             // Visual description (for ScenePlate & portrait)
    pub visual_condition: Option<String>, // Persisted physical wear/wounds (heroes & NPCs!)
    pub voice: Option<VoiceProfile>,      // Rhythm, diction, verbal tics, voice_id/pack
    pub backstory: Option<CharacterBackstory>, // history, interests, values, sore_spots
    pub attitude: Attitude,               // Friendly|Warm|Neutral|Guarded|Hostile + rapport score
    pub created_turn: u32,
    pub updated_turn: u32,
}
```

### 4.2 Append-Only Bi-Temporal Facts (Zep / Graphiti Model)
Nothing generated by the engine is ever overwritten in place. Every fact, relationship, promise, room detail, visual prop, rumor, price, or event is an append-only `CanonicalFact`:

```rust
pub enum FactKind {
    Event,          // Something that happened ("Bram broke open the cellar grate")
    Lore,           // Invented world/fantasy truth ("Salt-lanterns burn blue near drowned ghosts")
    Relationship,   // Directed bond between two entities ("orrin_pike owes_debt_to kess_vale")
    Promise,        // Explicit commitment or debt (tracks status: Open -> Fulfilled | Broken)
    Lead,           // Investigative/story thread (replaces flat story_leads Vec<String>!)
    RoomFeature,    // Architectural detail or prop ("Hidden brass trapdoor behind the hearth")
    TradeOrPrice,   // Stated prices, goods, or bargains ("Ferry crossing costs 3 silver")
    Condition,      // Injury, curse, disguise, or status change
    Ruling,         // Mechanical SRD 5.2.1 check/spell/combat outcome
    Secret,         // Hidden truth with explicit reveal_conditions & known_by list
}

pub enum FactVisibility {
    Public,                        // Common knowledge in-world
    Party,                         // Known to all heroes
    WitnessedOnly,                 // Known ONLY to `witness_ids` (strict epistemic isolation!)
    PrivateTo(Vec<EntityId>),      // Specific hero(es) or NPC(s) only
    DmOnly,                        // Hidden world/plot truth (NEVER given to Pass-2 NPCs or player UI)
}

pub struct CanonicalFact {
    pub id: FactId,
    pub kind: FactKind,
    pub text: String,                      // Atomic, self-contained proposition (<= 240 chars)
    pub subject_id: EntityId,              // Primary entity
    pub related_ids: Vec<EntityId>,        // Graph edges (targets, items, factions)
    pub place_id: Option<EntityId>,        // Where it happened or applies
    pub witness_ids: Vec<EntityId>,        // Exact heroes + NPCs present when established
    pub visibility: FactVisibility,
    pub salience: u8,                      // 1 (flavor) .. 5 (pinned campaign canon)
    // Bi-temporal intervals (Graphiti model):
    pub valid_from_world_min: u64,         // In-world WorldClock minute when truth began
    pub valid_until_world_min: Option<u64>,// Set on supersession — NEVER deleted!
    pub created_turn: u32,
    pub superseded_by: Option<FactId>,     // Explicit causal lineage
    pub source_turn_seq: u64,              // For deterministic rewind & replay
    pub reveal_conditions: Option<String>, // For FactKind::Secret
    pub body_digest: [u8; 32],             // SHA-256 deduplication & dossier cache key
}
```

### 4.3 Separating Canonical Truth from NPC Beliefs & Rumors (`NpcBelief`)
Following `planning/long-horizon-state.md:56` and `df-knowledge::beliefs`:
- **Canonical Facts** answer *"what is actually true in the world right now?"* (`valid_until_world_min.is_none()`).
- **`NpcBelief`** answers *"what does NPC X believe, and why?"*:
  - `holder_id: EntityId`, `claim: String`, `about_ids: Vec<EntityId>`, `source: Witnessed(FactId) | ToldBy(EntityId, turn) | Rumor | OwnSecret`, `confidence: Certain | Suspects | Mistaken`, `active: bool`.
  - Enables rich fantasy drama (an NPC can sincerely lie, hold an outdated rumor after an off-screen event, or mistakenly blame the wrong faction) **without corrupting canonical truth!**
- **Witnessed Beats Fixed Forever:** Every spoken turn records `present_entity_ids` (all heroes + NPCs actually in the room at that exact moment). An NPC walking into Room A on Turn 14 **cannot** see beats from Turns 10–13 — AND beats are stored in `StoryMemoryStore` indexed by `(place_id, witness_ids)`, not a global 24-element FIFO that evicts Room A when you visit Room B!

### 4.4 Zero-Uncommitted-Canon Guarantee (How It Never Forgets Anything It Generates)
Every generative touchpoint writes straight back to the Fact Graph:
1. **Turn 0 (World & Story Forge):** Seeds all factions, Fronts, NPCs, secrets, bonds, places, ways, evidence nodes, and world rules (`FactKind::Lore`) into `StoryMemoryStore` immediately.
2. **Every Turn (Pass 1 Structured Deltas):** Pass 1 emits typed `fact_deltas` (`AssertFact`, `SupersedeFact`, `ResolveLeadOrPromise`, `AddRoomFeature`, `MoveEntity`, `AddBelief`, `RevealSecret`).
3. **Async Canon Harvester (Safety Net for Improvised Prose):** Whenever `turn.narration` or Pass-2 `npc_speech` is committed, a fast, cheap background extraction pass (e.g. small/fast model tier, non-blocking for player latency!) compares the spoken prose against `fact_deltas` emitted that turn. If the prose casually invented a concrete canon detail (e.g., *"the ferryman's missing left thumb"*, *"3 silver for passage"*, *"the Sunken Bell tolls at midnight"*) that Pass 1 forgot to put in `fact_deltas`, the Harvester commits it as a `CanonicalFact` (`salience: 2–3`, linked to the current room & witnesses) before the next turn begins!
4. **Rolling Entity Dossiers & Arc Compaction:** Whenever an entity accumulates `>= 12` new facts since its last dossier hash (`body_digest` chain), a background job regenerates a concise `EntityDossier` (`<= 600` chars) stored in `df_story.entity_dossiers` (or local JSON), preserving every open promise, grievance, relationship, and active secret without token bloat.

### 4.5 Hybrid Audience-First Retrieval (`df-knowledge::retrieve_context`)
Before EVERY Pass-1 or Pass-2 call, Pure Rust builds a deterministic, token-budgeted **Context Pack** — strictly filtering by `Audience` **BEFORE** scoring or ranking:

```
Context Budget (~2,800–3,600 tokens for Pass 1; ~900–1,400 tokens for Pass 2)
├── Tier 0 — Always-On Anchors (Pinned, never evicted)
│   ├── World Charter (1-line tone/weird-fantasy rules + active Fronts & Clocks)
│   ├── Current Location (PlaceNode + RoomBlueprint + RoomState + exits with travel_min)
│   ├── Party Sheet (REAL level, HP, AC, key abilities/proficiencies, inventory, coins, conditions, hero hooks)
│   └── Open Unresolved Leads & Active Promises (all active, ranked by salience/recency — NEVER sliced at 12!)
├── Tier 1 — 1-Hop Entity Graph Expansion (Deterministic)
│   ├── Full EntityCards for every NPC in the current room + 1-hop faction/bond neighbors
│   └── Active non-superseded CanonicalFacts linked to current place or present entities (top 12 by salience+recency)
├── Tier 2 — Hybrid Cold Recall (RRF over BM25 + Entity Overlap + Optional pgvector Cosine)
│   ├── Query = player input + active room/entities + active Fronts
│   ├── Score = 0.45*RRF(lex, vec) + 0.25*EntityOverlap + 0.15*Salience + 0.15*RecencyDecay
│   └── Pulls top 8 historical facts/dossiers from Turn 1..N (works identically at Turn 5 or Turn 150!)
└── Tier 3 — Verbatim Working Tail
    └── Last 8 complete exchanges (structured turn summaries + verbatim lines for immediate prose rhythm)
```

---

## 5. Core Subsystem 2: Interesting, Plausible Fantasy World & Story Forge

### 5.1 Replacing Hardcoded `"Lantern Crossroads"` with Dynamic World Charter Generation
Both **Story Mode** and **Free Roam** run the **same unified Two-Pass World & Story Forge** (consuming `StoryBrief`, `SessionZeroConstraints`, and party hero backstories!):

- **The "Grounded Wonder" Fantasy Spec (Built into Pass-1 Prompt):**
  Fantasy shouldn't read like a generic medieval tax ledger *or* incoherent dream-soup. Every generated region/settlement MUST establish:
  1. **One Unmistakable Wonder** (*why this place can only exist in fantasy* — e.g., a harbor built inside the ribcage of a petrified leviathan whose marrow weeps lantern-oil; a desert bazaar where shadows detach at noon and must be tethered with copper thread).
  2. **One Lived-In Mundane Consequence** (*how ordinary people adapt to the wonder* — e.g., shadow-braiders charge two copper at the gate; marrow-tappers have blue-stained knuckles and a guild monopoly).
  3. **One Active Human Tension** (*why things are about to break* — two or three factions with competing desires, none of them cardboard caricatures).
- **2–3 Competing Factions (WWN-Inspired):** Each faction has `{ id, name, desire, method, leverage, aesthetic_tell, voice_pack_id, relations }`.
- **1–2 Active Fronts (Dungeon World-Inspired):** Each Front has `{ id, name, faction_id, urgency_clock (0..4), portents: [4 escalating visible signs], impending_doom }`. Every long rest, major travel leg, or ignored crisis deterministically advances a Front via `df-world` so the world feels genuinely alive!
- **Typed Clocks (Blades-in-the-Dark-Inspired):** Replaces the fragile string `active_obstacle_key`! Any tension (stealth alert, lock/ritual progress, faction suspicion, collapsing bridge, social persuasion) is a typed `NarrativeClock { id, name, kind: Danger|Progress|Race, segments: 4|6|8, filled: u8, on_fill_consequence }`. Clocks cannot be bypassed by renaming a key — when `filled == segments`, Rust forces the consequence!

### 5.2 Fixing Two-Pass Generation & Making the Bridge 100% Lossless
1. **Pass 1 (`world_and_cast_spine`):** Generates `WorldCharter` (genre, wonder, norms, weather/season), `Factions` (2–3), `Fronts` (1–2), `Cast` (6–10 NPCs with `look`, `voice`, `backstory`, `secrets` + `reveal_conditions`, `home_place_id`), and `Bonds` (directed web).
   - **Hard Rust Pass-1 Validation (`validate_spine_v2`):** Validates ALL Pass-1 fields — including `secrets` (`plain_id`, `known_by` valid IDs, non-empty `reveal_conditions`), `faction` refs, `front` portents, `bonds` (no self-bonds, valid endpoints), `hook`/`truth`/`motive`, and SRD 5.2.1 IP hygiene — **before Pass 2 ever runs!** (Fixes the current bug where Pass 2 burns 3 retries on bad Pass-1 secrets.)
2. **Pass 2 (`atlas_and_storylets`):** Given the validated Pass-1 spine, generates:
   - **Rich `WorldAtlas`** (4–8 distinct `PlaceNode`s across varied `PlaceKind`/`PlaceScale` with real `travel_minutes`, compass layout, `RegionAtlas.look`, sensory dressing, multi-stage `StoryWay`s, and opening room occupants placed in their true `home_place_id` — fixing the bug where Scene 2/3 NPCs spawned in Scene 1!).
   - **Storylet Pool:** `Evidence` DAG (`needs`, `flaw`, `planted_by`), `StoryEncounter`s (linked to SRD `EncounterSpec` / `battle_level`), `StorySurprise`s (`setup_scene <= reveal_scene`, `foreshadowing`, `trigger`), and `closing_questions`.
   - Validated via `df_narrative::validate_story_coherence` (DAG cycle check, scene-order check, referential integrity).
3. **100% Lossless Turn-0 Commit:** The Forge writes directly into `NarrativeRuntimeState` (`WorldAtlas` + `StoryMemoryStore` + `StoryRuntimeState`). Nothing is stripped or re-mapped through a lossy adapter.
4. **True Multi-Arc Sequels (`arc_rollover`):** When an arc concludes (in Free Roam) or resolves its `closing_questions` (in Story Mode → proper Epilogue!), Arc N+1's Forge receives Arc N's compressed canon summary, surviving/fallen NPCs, faction outcomes, open promises, and hero deeds.

---

## 6. Core Subsystem 3: The Tight 3-Stage Turn Pipeline & Fail-Closed Canon Gate

Instead of Engine A's overloaded 29-field prompt OR Engine B's 12-call latency spiral, every player turn executes **one tight, deterministic pipeline** (typically **1–2 LLM calls**, max 3 only on a triggered verifier retry):

```mermaid
sequenceDiagram
    participant P as Player / Phone
    participant R as Rust Engine (df-narrative + df-knowledge + df-world)
    participant D as Pass 1: Director Beat (LLM)
    participant N as Pass 2: Epistemic NPC (LLM, if speaking)
    participant G as Fail-Closed Canon Gate (Rust + Targeted Check)
    participant H as Async Canon Harvester (Post-Commit)

    P->>R: Player action / travel / roll outcome
    R->>R: Stage 1: Advance df-world clock/schedules, evaluate Fronts/Clocks/Storylets, build Scoped Context Pack
    R->>D: Stage 2: Tight Director Beat (~14 fields: narration, npc_beat_intent, mechanics, fact_deltas, clock_deltas)
    D-->>R: DirectorTurn (NO draft NPC line to throw away!)
    R->>G: Deterministic Gate #1 (entities, exits, clocks, authority, spoiler check) — active on ALL attempts!
    opt If npc_beat_intent is Some(speaker_id)
        R->>N: Stage 3: NPC EntityCard + Witnessed Facts + Beliefs + Pass-1 narration (raw dice stripped)
        N-->>R: In-character spoken line + optional belief/reveal update
        R->>G: Secret-leak & voice check (on fail: retry once, then safe non-leaking fallback)
    end
    R->>R: Atomic commit to WorldAtlas + StoryMemoryStore + Live/Save Checkpoint
    R-->>P: Stream narration, TTS, ScenePlate, Clues, Phone Cards
    R--)H: Background Canon Harvester (extracts any unlogged concrete prose details -> StoryMemoryStore)
```

### Key Tightening Upgrades Inside This Pipeline
1. **Pass 1 emits `npc_beat_intent`, NOT a draft line:**
   - `{ speaker_id, addressee_id, communicative_goal, emotional_beat, granted_new_info: Vec<String> }`.
   - Pass 2 receives **Pass 1's actual `narration`** (with mechanical dice/DC numbers stripped!) + the NPC's own `EntityCard` (`role`, `backstory`, `voice`, `attitude`, `promises`), `witnessed_facts`, and `npc_beliefs`.
   - Result: **Zero wasted double-generation, zero Pass-1/Pass-2 contradiction, zero omniscient Pass-1 fallback leak!** (If Pass 2 fails after retry, a safe, short in-character fallback line is emitted from `speaker_name` + `emotional_beat` without ever exposing Pass-1 omniscient context.)
2. **Slimmed, Focused Pass-1 Schema (29 fields → ~14 coherent fields):**
   - Drop dead `story_lead_update`, collapse fragmented `npc_canon_updates`/`action_record`/`hero_deeds`/`visual_condition_updates` into ONE clean `fact_deltas: Vec<FactDelta>` + `clock_deltas: Vec<ClockDelta>`.
   - Explicit `DM-ONLY SECRETS RULE` in `STORYTELLER_TURN_INSTRUCTION`: *"Never reveal, hint directly at, or place in player-visible prompts/leads any fact marked `DmOnly` or `Secret` unless its `reveal_conditions` were just met on screen."*
3. **Fail-Closed Canon Gate Active on ALL Attempts (Fixing the Attempt-2 Bypass!):**
   - **Pure Rust Gate (0 ms, runs on Attempt 1 AND Attempt 2):**
     - Rejects dead/captured/missing NPCs appearing in `scene_npcs`, `npc_beat_intent.speaker`, or `occupant_updates` without an explicit `transition_reason` + valid causal fact.
     - Rejects invalid exits/teleports; validates `apply_spatial_update` atomically (never silently dropping `discoveries` or `place_mutations`!).
     - Enforces `NarrativeClock` caps (when a danger/progress clock fills, blocks stall retries and forces resolution/escalation).
     - Enforces SRD mechanical authority (a narration cannot claim a spell cast, combat kill, or item gained without the corresponding resolved mechanic).
   - **Targeted Fast Semantic Verifier (runs ONLY when the turn touches a `Secret`, `DmOnly` plot node, or failed check):**
     - Ported from Engine B's battle-tested `HIDDEN_INSTRUCTION` + `AUTHORITY_INSTRUCTION` (`story_narrate.rs:288-337`), run as a single fast JSON check (~300 tokens). If Attempt 2 still fails a hard spoiler/retcon check, deterministically redact/fallback rather than silently shipping a broken turn!
4. **Unified Post-Roll & Battle Aftermath Commit:**
   - `run_post_roll_resolution_beat` calls the **exact same `commit_director_turn()`** function as normal turns — automatically supporting `magic_action`, `spatial_update`, `room_blueprint`, `Clock`/`Front` progression, and `arc_rollover`!
   - Battle triggers construct a real `EncounterSpec` (carrying `PlaceNode.battle_level` / biome + NPC `EntityId`s), and battle completion runs `apply_battle_aftermath()` writing NPC fates (`Dead`/`Fled`/`Captured`), hero wounds (`visual_condition`), room state changes, and loot directly into the Fact Graph and `WorldAtlas`.
5. **Visual Continuity & Unified Saves:**
   - `RoomBlueprint` supports **additive `append_feature()`** (locks core architecture/lighting/palette for anchor stability while allowing newly discovered doors/props/zones to persist visually!).
   - Fix `scene_plate.rs` bugs: include all present `EntityCard` looks even on unblueprinted rooms, pass actual `camera_shot` to `cast_sheet_options_for_shot`, and read cast ONLY from the unified `EntityCard` table (zero stale `story.json` leakage into Free Roam SAM3!).
   - **One Unified Save Format (`SavedAdventure` v2, backward-compatible via `#[serde(default)]`):** Persists `WorldAtlas`, `StoryRuntimeState`, `StoryMemoryStore` snapshot/cursor, `CluesState`, `hero_visual_conditions`, `npc_voice_aliases`, and `speaker_aliases`. `PauseSave` works identically in **both** Story Mode and Free Roam — and NEVER wipes `live-state.json` / `story-spine.json` if capture fails!

---

## 7. Phased Implementation Plan & Verification Gates

Each phase is self-contained, shippable, and gated by concrete automated tests (`rustfmt --check`, native + `wasm32` `clippy -D warnings`, focused `cargo test`, and live multi-turn verification).

### Phase 0 — Stop the Bleeding (Critical Data-Loss, Leak & Guard Fixes)
- **Scope:**
  1. Fix `PauseSave` in `seat/routes.rs` & `seat/saves.rs`: persist `StorySpineState`, `WorldAtlas`, `clues-state`, `hero_visual_conditions`, and `npc_voice_aliases` in `SavedAdventure`; NEVER clear live checkpoints if save fails; support Free Roam pause/resume cleanly.
  2. Fix `ask_storyteller_turn_with_guard` so guards stay active on Attempt 2; extend dead/captured/missing NPC check to `npc_speech.speaker` and `occupant_updates`.
  3. Add explicit `DM-ONLY SECRETS` withhold rule to `STORYTELLER_TURN_INSTRUCTION`.
  4. Fix `WitnessedBeat` to store `present_npcs` + partition per `place_id` (no cross-room eviction, no late-arrival leaks); stop Pass-2 fallback from speaking omniscient Pass-1 lines; pass speaking NPC's `NpcCanonEntry` into Pass-2 and stop sending empty `npc_knows` in NPC exchanges; stop leaking raw dice/DC `roll_summary` into Pass-2.
  5. Fix `scene_plate.rs` stale `story.json` SAM3 leakage in Free Roam and hardcoded `MediumEnsemble` cast-sheet shot.
  6. Fix `persona/story.rs::check_spine` to validate Pass-1 `secrets` and `hook`/`truth`/`motive`.
- **Verify:** Unit tests covering Free Roam pause/resume roundtrip, late-arriving NPC isolation, Pass-2 failure fallback (asserting zero DM-secret leakage), Attempt-2 dead-NPC rejection, and Pass-1 invalid secret rejection.

### Phase 1 — Unified Bi-Temporal Fact, Entity & Epistemic Memory Core (`df-knowledge`)
- **Scope:**
  1. Promote pure `StoryMemory` domain types (`EntityCard`, `CanonicalFact`, `NpcBelief`, `FactVisibility`, `FactKind`, `Scope`, `Scored`) + swappable `StoryMemoryStore` and `EmbeddingPort` traits into `df-knowledge`.
  2. Build `InMemoryFactIndex` + `JsonStoryMemoryStore` (zero PostgreSQL, atomic JSON persistence, BM25 lexical + 1-hop entity graph + salience + optional cosine RRF, strict audience-before-ranking, deterministic rewind by `source_turn_seq`).
  3. Replace nested `O(n²)` scans in `df-knowledge::perception` with indexed lookups.
  4. Add `retrieve_context()` producing the bounded Tier 0/1/2/3 Context Pack (including real hero level/stats/inventory).
- **Verify:** `df-knowledge` unit & property tests: bi-temporal supersession (time-travel vs current-truth queries), paired unauthorized/late-witness isolation tests (strictly equal observable outputs), 200-turn retrieval benchmark proving Turn-5 promises/secrets/prices are still recalled at Turn 150 within token budget, and exact rewind rollback.

### Phase 2 — Unified `df-narrative` Runtime + Lossless Two-Pass World & Story Forge
- **Scope:**
  1. Promote unified `WorldCharter`, `Faction`, `Front`, `NarrativeClock`, `StoryRuntimeState`, `WorldClock`, `Story` (backward-compatible serde), `CanonGate`, and `validate_story_coherence` into `df-narrative`.
  2. Upgrade Two-Pass World & Story Forge to generate dynamic **"Grounded Wonder"** worlds (2–3 Factions, 1–2 Fronts with Grim Portents, Cast with `voice`/`backstory`/`secrets`/`bonds`, varied `WorldAtlas` with real travel times & `ways`, `Evidence` DAG, `StoryEncounter`s, `StorySurprise`s) for **both** Story Mode and Free Roam (retiring hardcoded `"Lantern Crossroads"`!).
  3. Eliminate lossy `from_plotted_story` / `atlas_from_story` stripping — commit 100% of forged entities, secrets, bonds, lore, encounters, and surprises directly into `StoryMemoryStore` + `WorldAtlas` + `StoryRuntimeState`.
  4. Wire Arc 2+ `arc_rollover` with full Arc 1 canon summary, surviving/dead NPCs, faction outcomes, and open promises; add Story Mode `Epilogue` over `closing_questions`.
- **Verify:** Coherence & roundtrip tests proving 0% field loss from Forge -> Turn 0 state across 8 genres, dynamic Free Roam world diversity tests, and Arc 1 -> Arc 2 continuity tests.

### Phase 3 — Tight 3-Stage Turn Pipeline, Canon Harvester & Fail-Closed Gate (`df-table-host`)
- **Scope:**
  1. Slim Pass-1 Director schema from 29 fields to ~14 cohesive fields (`fact_deltas`, `clock_deltas`, `npc_beat_intent` replacing throwaway draft `npc_speech.line`).
  2. Wire Pass-2 Epistemic NPC Realization to consume `EntityCard` + `voice` + `witnessed_facts` + `npc_beliefs` + sanitized Pass-1 `narration`.
  3. Unify `run_post_roll_resolution_beat` onto the exact same `commit_director_turn()` path (fixing dropped `magic_action`, `spatial_update`, `pacing`, `arc_rollover`) and fix `apply_spatial_update` atomic error handling.
  4. Wire `CanonGate` (Rust invariants on all attempts + targeted fast spoiler/authority verifier when touching secrets/dm-only/failed rolls) and non-blocking async **Canon Harvester** + rolling `EntityDossier` compaction.
  5. Allow additive `RoomBlueprint::append_feature()` so newly revealed room features persist visually.
- **Verify:** Deterministic fake-LLM multi-turn integration suite (50-turn stress run verifying zero dead-NPC retcons, zero spoiler leaks, clock-fill enforcement, Pass-1/Pass-2 dialogue coherence, and Harvester capturing improvised prices/props).

### Phase 4 — Living World Clock (`df-world` Bridge) & Battle Aftermath Writeback
- **Scope:**
  1. Unify `WorldClock` (minutes) with `df-world::LogicalTime` (reusing `world_experience.rs`'s proven pure-adapter pattern) so rests, travel, and elapsed time fire due `df-world` events, move off-screen NPCs on schedules, tick active `Fronts` (emitting visible Grim Portents), and apply environmental deltas in **both** Free Roam and Story Mode.
  2. Wire `PlaceNode.battle_level` + `EncounterSpec` on combat handoff and `apply_battle_aftermath()` on combat return (writing NPC deaths/captures, hero wounds, room damage, and loot straight back into `StoryMemoryStore` & `WorldAtlas`).
- **Verify:** Pause/resume overnight test (zero wall-clock drift), 8-hour long-rest off-screen simulation test (NPC moves + Front portent advances), and Battle -> Aftermath -> Post-Battle Narration continuity test.

### Phase 5 — Hosted PostgreSQL `StoryMemoryDb` Adapter & Legacy Engine B Cleanup
- **Scope:**
  1. Add migration `0096_story_memory_bitemporal.sql` (adding `witness_entity_ids`, `valid_from_world_min`, `valid_until_world_min`, `salience` to `df_story.story_memory` + GIN index on `witness_entity_ids`).
  2. Implement `StoryMemoryStore for df_persistence::story_memory::StoryMemoryDb` and `EmbeddingPort for df_providers::embeddings::NativeEmbeddingProvider`; wire config-driven selection in `df-table-host` (PostgreSQL when hosted DB configured, `JsonStoryMemoryStore` + `NoopEmbeddingProvider` in local dev).
  3. Decouple remaining non-story callers (`speech/*` -> `persona::judge_route`, `CONTENT_SAFETY_DIRECTIVE` -> `df-narrative`) and convert `persona/story*.rs` into thin `dev-surfaces` wrappers over `NarrativeDirector` (retiring duplicated Engine B logic cleanly once `market-thread.sh` is migrated).
  4. Update `planning/built-interfaces.md` and prune stale planning notes.
- **Verify:** Live PostgreSQL hybrid recall integration test (pgvector + FTS + RLS + witness pre-filtering + replay via `memory_recalls`), local dev zero-Postgres smoke test, and full workspace `cargo check`/`clippy`/`test`.

---

## 8. Key Open Decisions Before Coding

1. **Canon Harvester model tier:** Should the async post-turn Canon Harvester run on a fast/cheap model tier (e.g. `gpt-4.1-mini` / `gemini-flash` via the existing `TextRoute` config) by default, with an opt-out toggle in dev? *(Recommended: yes — keeps turn latency 0 ms while guaranteeing zero improvised details are lost.)*
2. **Legacy `market-thread.sh` shell runner:** Should Phase 5 migrate `market-thread.sh` onto the unified `NarrativeDirector` endpoints or retire the old `/dev/persona/story/*` routes once our Rust 50-turn integration suite replaces it? *(Recommended: keep thin `dev-surfaces` shims through Phases 0–4, then migrate/retire in Phase 5.)*
3. **Starting scope:** Ready to begin with **Phase 0 + Phase 1** (fix the critical data-loss/leak bugs and stand up the unified Bi-Temporal Fact & Entity Memory core in `df-knowledge`), or would you like to review/adjust any part of the v2 design first?

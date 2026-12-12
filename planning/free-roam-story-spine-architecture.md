# Free Roam Campaign Spine, World Time/Place Canon, Persistent Character & Action Ledger, Anti-Stalling Pacing & Storyteller Model Upgrade (`ALPHA-156`, `ALPHA-111`)

Date: 2026-12-11
Status: Implementation-ready architectural blueprint & engineering brief (targeted for `v0.6.6`)
Governing references: [Narrative engine](narrative-engine.md), [Long-horizon state](long-horizon-state.md), [Alpha playtest log](alpha-playtest-log.md) (`ALPHA-156`, `ALPHA-111`, `ALPHA-069`, `ALPHA-096`, `ALPHA-098`, `ALPHA-125`, `ALPHA-135`), [Visual evidence gallery](clue-visual-gallery.md), [Narrative-to-battle architecture](narrative-to-battle-architecture.md), [Coding style](coding-style.md), [Florida LLC legal & business plan](florida-llc-legal-and-business-plan.md).

---

## 0. Diagnosis: Live Failure Analysis (`session=13701670`, Turns 71–80)

Live playtesting on `session=13701670` (`mode=free_roam`, Turn 80, `Nell's Rope Stall`) exposed seven compounding architectural defects in `crates/df-table-host/src/narrative/{turn_loop.rs, scene_plate.rs}`, `crates/df-table-host/src/narrative.rs`, and `crates/df-table-host/src/text.rs`:

1. **Context Amnesia & Vanishing Character Actions (`MAXIMUM_TRANSCRIPT_TURNS = 16`):**
   - `build_turn_facts` (`turn_loop.rs:1883`) sends only the last 16 `heard` lines plus `state.story_leads`. Past Turn ~25+, every earlier event, NPC rescue, promise, and hero deed scrolls completely out of context.
   - **Observed break (Turns 73–74):** The Storyteller forgot Orrin Pike had already been rescued from the sewer and put him *back* inside Nell's locked chest. Silvain explicitly called it out (*"What happened? Weren't you in the market place after we pulled you out from the rope?"*), forcing a clunky retcon (*"a silver thread caught my cuff and dragged me into this chest"*).
2. **No Authoritative World Time or Time-Stamped Place Continuity:**
   - Free Roam has no `WorldClock`, so time-of-day never advances coherently across hours of investigation, travel, or rests; scene plates stay frozen at morning mist forever, NPCs have no sense of when an earlier event occurred, and 3D battle lighting cannot reflect dusk/nightfall.
3. **No Hidden Storyteller Story Bible / Adventure Spine:**
   - Unlike Story mode (`persona::story::plot_from_setup`), Free Roam (`open_opening_scene`, `narrative.rs:852`) spawns `DmLoopState` with zero hidden antagonist, zero ground-truth mystery, zero stakes, and zero flexible milestones — causing mysteries to drift indefinitely without converging toward a climax.
4. **Fractal Micro-Stalling (10 Consecutive Turns on One Chest):**
   - Turns 71–80 burned **10 turns and 4 skill checks** opening a single wooden chest despite Silvain rolling a **Natural 20 (`d20(20)+6 = 26 vs DC 15`)** on Turn 71. Each success spawned a nested sub-obstacle: `iron lock` → `white crystal seam` → `floorboard groove` → `brass peg` → `taut silver loop` → `hairline crack` → `slack loop` → `cuff stitching hook`.
5. **Clue Pollution (`story_leads` Flooded by Ephemeral Micro-Steps):**
   - On Turn 80, **all 8/8 `story_leads`** were single-turn lockpicking micro-steps of that one chest (`Mending Seal`, `Breath Behind the Lock`, `The Missing Potter`, `The Lingering Thread`, `The Brass Peg`, `The Stilled Seal`, `The Freed Loop`, `The Cuff Hook`), crowding out every overarching plot clue.
6. **Global Party Broadcast `Act` Suggestions (`ALPHA-111`):**
   - `apply_storyteller_turn` (`turn_loop.rs:4217`) broadcasts one shared `Asking` to every seat (`talk.ask(seat_ids, final_asking)`). On Turn 79, Adolferu tapped Silvain's card verbatim: *"I ease my pick beneath the slack loop and lift it clear of the brass peg **while Adolferu holds steady**."*
7. **Storyteller Prose & Reasoning Constrained by Cheap Vision/Fast Default Model (`gpt-6-luna`):**
   - `ask_storyteller_turn` (`turn_loop.rs:3068`) calls `text.persona_route(None)`, sharing the lightweight `gpt-6-luna` default with fast helper checks instead of routing Storyteller writing and campaign-spine synthesis to a dedicated frontier writing model (`gpt-6.2-sol` via `DF_TEXT_STORYTELLER_MODEL`).

---

## 1. Hard Constraints & Architectural Alignment

1. **Full-Stack Rust Only (`df-table-host`, `df-commerce`):** Zero JS/TS application code; zero breaking WASM wire changes required in `df-playground` (per-seat `SeatAsk` already exists on `SeatTalk::asks: BTreeMap<u64, SeatAsk>` and `GET /play/seat/view` already reads `talk.ask_of(seat)`).
2. **Zero Keyword / Word-List Matching for Gameplay Decisions:** Every narrative classification (`LeadScope`, `LeadAction`, `MilestoneStatus`, `NpcCanonStatus`, `ActionOutcome`, `ActionTag`, `active_obstacle_key`, `time_advance_minutes`, `world_move_injected`) uses strict closed JSON Schema enums/types validated deterministically in Rust against canonical IDs and bounds.
3. **Strict Epistemic Firewall (Defense in Depth):**
   - The unified server-only sidecar **`<players_dir>/story-spine.json`** stores `StorySpineState` (`CampaignSpine` + `WorldClock` + `CharacterLedger` + `ActionChronicle` + `PacingGuard`) atomically via `crate::atomic_file::write_atomically`.
   - **Hidden DM secrets** (`premise`, `antagonist`, `central_mystery`, `stakes`, unreached `milestones`) are injected **ONLY** into Pass 1 (`build_turn_facts`). They are **NEVER** serialized into `live-state.json`, `SeatView`, `SeatPages`, `ClueNote`, `WorldAtlas`, `SceneChange`, or Pass 2 (`build_npc_epistemic_facts`).
   - **Public/shared environmental truth** (`WorldClock` day/time/period/weather + current `Place`) flows cleanly to Pass 1, Pass 2 NPCs, `scene_plate.rs`, and 3D battle `EncounterSpec.lighting`.
   - **NPC-witnessed history** in Pass 2 stays strictly isolated per `ALPHA-069` / `ALPHA-096`: an NPC receives only `world_time`, current-room `witnessed_beats`, and past `ActionRecord`s where that NPC was an actual participant (never deeds done behind their back in another room!).
4. **SRD 5.2.1 (CC-BY-4.0), Zero WotC PI, Session Zero & Stripe AUP PG-13:**
   - Both `CAMPAIGN_SPINE_INSTRUCTION` and `STORYTELLER_TURN_INSTRUCTION` embed `content_safety_rule!()`, forbid `"Dungeon Master"` (use `"Storyteller"`), ban all Wizards of the Coast Product Identity (no Beholder, Mind Flayer/Illithid, Displacer Beast, Carrion Crawler, Githyanki, Umber Hulk, Yuan-ti, Forgotten Realms, Waterdeep, Baldur's Gate, Eberron, Ravenloft, Planescape, Strahd, Vecna, Mordenkainen, Tasha, Xanathar), and enforce `SessionZeroConstraints` (`humour`, `violence`, `lines`, `veils`).
5. **Swappable Edges & Single Surface Reuse:**
   - All model calls flow through `TextRuntime` (`crates/df-table-host/src/text.rs`) and `SessionSpendLedger` — provider/model selected via config (`DF_TEXT_STORYTELLER_MODEL`), never hardcoded in logic.
   - Reuses `df_narrative::story_blueprint::StoryGenre`, `ClueNote::worked_out`, `crate::atomic_file::write_atomically`, `Speech::npc_voice_slug`, `ask_storyteller_turn`'s single corrective retry (`ALPHA-087`), and harmonizes with `ALPHA-125`/`ALPHA-135` (`clues-state.json`) and `ALPHA-098` (split-party asks).

### System Architecture & Dataflow

```mermaid
flowchart TD
    Open["open_opening_scene / resume_from_checkpoint"] -->|"Free Roam (bg) / Retroactive Upgrade"| SpineBoot["story_spine::bootstrap_spine() [storyteller_route: gpt-6.2-sol]"]
    Open -->|"Story Mode ($0 adapter)"| StoryAdapt["StorySpineState::from_plotted_story()"]
    SpineBoot -->|"Atomic write"| Sidecar["<players_dir>/story-spine.json (SERVER-ONLY)"]
    StoryAdapt -->|"Atomic write"| Sidecar

    Sidecar -->|"DM Bible + Pacing + Relevant Actions + CharacterLedger + WorldClock"| TurnFacts["Pass 1: build_turn_facts()"]
    Sidecar -->|"WorldClock (day/time/period/weather)"| PlatePrompt["scene_plate.rs: build_room_plate_prompt()"]
    Sidecar -->|"WorldClock -> EncounterSpec.lighting"| BattleLaunch["battle_session.rs: launch_battle()"]

    TurnFacts --> Storyteller["Pass 1: StorytellerTurn [storyteller_route: gpt-6.2-sol]"]
    Storyteller -->|"time_advance_minutes + weather_update"| Clock["WorldClock::advance()"]
    Storyteller -->|"spine_delta + action_log_entry + character_updates"| Ledger["apply_spine_turn_updates() + Anti-Retcon Guard"]
    Clock --> Sidecar
    Ledger --> Sidecar

    Storyteller -->|"lead_update (MacroPlot vs TacticalDetail)"| LeadGate["apply_lead_update()"]
    LeadGate -->|"MacroPlot"| ClueBoard["story_leads + TV/Phone Clue Board"]
    LeadGate -->|"TacticalDetail"| RoomState["current_room.state_changes (ephemeral)"]
    Storyteller -->|"active_obstacle_key + roll_request"| Pacing["PacingGuard::advance()"]
    Pacing --> Sidecar
    Storyteller -->|"seat_asks[]"| PerSeat["SeatTalk::ask_per_seat() -> per-phone Act tab"]

    Storyteller -->|"npc_speech (speaker + npc_knows)"| NpcPass["Pass 2: build_npc_epistemic_facts() [persona_route: gpt-6-luna]"]
    Clock -->|"Public WorldClock only"| NpcPass
    Sidecar -. "HIDDEN DM BIBLE BLOCKED" .-> NpcPass
    Sidecar -. "HIDDEN DM BIBLE BLOCKED" .-> PerSeat
```

---

## 2. Pillar 1: Persistent World Time & Place as First-Class Canon (`WorldClock` + `Place`)

Per [Long-horizon state](long-horizon-state.md), in-world time advances ONLY through accepted story transitions (never wall-clock elapsed time while a session is paused). Every turn, every action record, every character sighting, every scene plate, and every battle launch anchors explicitly to **`WorldClock` + canonical `WorldAtlas` `place_id`/`place_name`**.

### 2.1 Rust Types (`crates/df-table-host/src/narrative/story_spine.rs`)

```rust
pub(crate) const MAXIMUM_TIME_ADVANCE_MINUTES: u16 = 480; // 8h Long Rest ceiling per turn
pub(crate) const MAXIMUM_WEATHER_CHARS: usize = 80;

/// Closed 8-band time-of-day period derived deterministically from `WorldClock::hour`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum DayPeriod {
    Dawn,      // 05:00..=06:59
    #[default]
    Morning,   // 07:00..=11:59
    Midday,    // 12:00..=13:59
    Afternoon, // 14:00..=16:59
    Dusk,      // 17:00..=19:59
    Evening,   // 20:00..=21:59
    Night,     // 22:00..=23:59 and 01:00..=04:59
    Midnight,  // 00:00..=00:59
}

impl DayPeriod {
    pub(crate) const fn from_hour(hour: u8) -> Self {
        match hour % 24 {
            5..=6 => Self::Dawn,
            7..=11 => Self::Morning,
            12..=13 => Self::Midday,
            14..=16 => Self::Afternoon,
            17..=19 => Self::Dusk,
            20..=21 => Self::Evening,
            0 => Self::Midnight,
            _ => Self::Night,
        }
    }

    pub(crate) const fn key(self) -> &'static str { /* snake_case */ }

    /// Natural lighting directive injected into `scene_plate.rs` for outdoor or windowed spaces.
    pub(crate) const fn plate_lighting_cue(self) -> &'static str {
        match self {
            Self::Dawn => "early dawn pale blue-gold horizon light, long cool shadows, lingering dew",
            Self::Morning => "crisp morning sunlight at a low angle, cool clear air",
            Self::Midday => "bright high overhead daylight, short crisp shadows",
            Self::Afternoon => "warm slanted afternoon sunlight, rich amber highlights",
            Self::Dusk => "low golden-crimson twilight dusk, street lanterns just being lit",
            Self::Evening => "deep indigo evening twilight, warm oil-lantern and hearth glow dominating",
            Self::Night => "dark night sky outside, dim moonlight with localized warm torch and lantern pools",
            Self::Midnight => "pitch-dark midnight outside, stark shadow and flickering lantern light only",
        }
    }

    /// Maps in-world time to `EncounterSpec.lighting` (`bright | dim | darkness | sunlight`)
    /// for outdoor/windowed 3D battlefields (`planning/narrative-to-battle-architecture.md` §3.2).
    pub(crate) const fn outdoor_battle_lighting(self) -> &'static str {
        match self {
            Self::Morning | Self::Midday | Self::Afternoon => "sunlight",
            Self::Dawn | Self::Dusk | Self::Evening => "dim",
            Self::Night | Self::Midnight => "darkness",
        }
    }
}

/// Compact immutable timestamp stamped onto every `ActionRecord` and character sighting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct WorldTimestamp {
    pub(crate) day: u32,
    pub(crate) hour: u8,
    pub(crate) minute: u8,
}

impl WorldTimestamp {
    pub(crate) fn format_compact(self) -> String {
        format!("Day {} {:02}:{:02}", self.day.max(1), self.hour % 24, self.minute % 60)
    }
}

/// Authoritative in-world clock persisted in `<players_dir>/story-spine.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct WorldClock {
    pub(crate) day: u32,
    pub(crate) hour: u8,
    pub(crate) minute: u8,
    pub(crate) period: DayPeriod,
    pub(crate) weather: String,
}

impl Default for WorldClock {
    /// Matches Free Roam's Lantern Crossroads dawn-mist opening (`narrative.rs:1322`).
    fn default() -> Self {
        Self {
            day: 1,
            hour: 7,
            minute: 30,
            period: DayPeriod::Morning,
            weather: "cool morning mist".to_owned(),
        }
    }
}

impl WorldClock {
    pub(crate) fn timestamp(&self) -> WorldTimestamp {
        WorldTimestamp { day: self.day.max(1), hour: self.hour % 24, minute: self.minute % 60 }
    }

    /// Deterministically advances the clock by `minutes` (clamped to `0..=480`) and recomputes
    /// `period`. Returns `true` if `period` or `day` changed (triggering plate lighting freshness).
    pub(crate) fn advance(&mut self, minutes: u16, weather_update: Option<&str>) -> bool {
        let clamped = u32::from(minutes.min(MAXIMUM_TIME_ADVANCE_MINUTES));
        let prev_day = self.day;
        let prev_period = self.period;
        let total_minutes = u32::from(self.hour % 24) * 60 + u32::from(self.minute % 60) + clamped;
        let added_days = total_minutes / 1_440;
        let rem = total_minutes % 1_440;
        self.day = self.day.max(1).saturating_add(added_days);
        self.hour = (rem / 60) as u8;
        self.minute = (rem % 60) as u8;
        self.period = DayPeriod::from_hour(self.hour);
        if let Some(w) = weather_update.map(str::trim).filter(|w| !w.is_empty()) {
            self.weather = truncate_chars(w, MAXIMUM_WEATHER_CHARS);
        }
        self.day != prev_day || self.period != prev_period
    }
}
```

### 2.2 Server-Authoritative Time Advancement & Cross-Subsystem Propagation

- **Every `StorytellerTurn` emits `time_advance_minutes: u16` (`0..=480`) + `weather_update: Option<String>`:**
  - `0–1` min: single rapid spoken exchange or reaction inside a conversation.
  - `2–5` min: inspecting a room, picking a lock, brief dialogue.
  - `10–30` min: moving across town districts, interviewing multiple locals, thorough search.
  - `60` min: SRD 5.2.1 Short Rest or long overland travel leg.
  - `480` min: SRD 5.2.1 Long Rest (advances cleanly to next morning!).
  - When moving between `WorldAtlas` places along an edge with `travel_minutes > 0`, the server enforces `effective_minutes = turn.time_advance_minutes.max(edge.travel_minutes)` so travel never takes 0 minutes!
- **Propagated to all 4 consumers:**
  1. **Storyteller (`build_turn_facts`):** `"world_time": { "day": 1, "clock": "09:15", "period": "morning", "weather": "cool morning mist" }` + `"current_place": { "place_id": "...", "place_name": "...", "parent_region": "..." }`.
  2. **NPC Epistemic Pass (`build_npc_epistemic_facts`):** `"world_time"` added to the isolated NPC prompt so NPCs react naturally to curfew, dusk bells, late-night visits, or weather.
  3. **Scene Plates (`scene_plate.rs`):** Pass `world_clock: Option<&WorldClock>` into `RoomPlatePromptInput` and `build_turn_plate_prompt_with_conditions` so every plate includes `"Time & weather: Day N, HH:MM (<period>), <weather> — <plate_lighting_cue>"`. When `WorldClock::advance` crosses a `DayPeriod` boundary (e.g. `Afternoon -> Dusk`), mark the current place's cached plate `dirty = true` so the next render updates outdoor/window lighting!
  4. **3D Battle Launch (`battle_session.rs`):** Forward `world_clock.period.outdoor_battle_lighting()` into `EncounterSpec.lighting` (when outdoor/windowed; interior dungeons/sewers remain `dim`/`darkness`).

---

## 3. Pillar 2: Hidden DM Story Bible (`CampaignSpine`), Persistent `CharacterLedger` & `ActionChronicle`

All persisted inside a single atomic server-only sidecar: **`<players_dir>/story-spine.json`**.

### 3.1 Complete Rust Data Model (`crates/df-table-host/src/narrative/story_spine.rs`)

```rust
pub(crate) const STORY_SPINE_FILE: &str = "story-spine.json";
pub(crate) const STORY_SPINE_SCHEMA_VERSION: u8 = 1;

pub(crate) const MAXIMUM_MILESTONES: usize = 6;
pub(crate) const MAXIMUM_NPC_CANON: usize = 48;         // stored durably; top 12 relevant projected
pub(crate) const MAXIMUM_HERO_DEEDS: usize = 12;        // durable deeds per seated hero
pub(crate) const MAXIMUM_PROMISES_PER_CHAR: usize = 6;
pub(crate) const MAXIMUM_ACTION_CHRONICLE: usize = 256; // durable append-only action log
pub(crate) const MAXIMUM_PROMPT_ACTIONS: usize = 14;    // injected per turn (chronological union)
pub(crate) const MAXIMUM_PROMPT_NPCS: usize = 12;       // injected per turn (present + recent + major)
pub(crate) const MAXIMUM_CANON_SUMMARY_CHARS: usize = 140;
pub(crate) const MAXIMUM_ANTAGONIST_CLOCK: u8 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ActPhase {
    #[default]
    Hook,
    Investigation,
    Escalation,
    Climax,
    Resolution,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MilestoneStatus {
    #[default]
    Pending,
    Active,
    Completed,
    Bypassed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum NpcCanonStatus {
    #[default]
    Alive,
    Rescued,
    Captured,
    Hostile,
    Dead,
    Fled,
    Missing,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum NpcDisposition {
    Allied,
    Friendly,
    #[default]
    Neutral,
    Wary,
    Hostile,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ActionOutcome {
    #[default]
    Success,
    Failure,
    Mixed,
    Discovery,
    Combat,
    Social,
    Travel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ActionTag {
    Milestone,
    Rescue,
    Combat,
    Promise,
    Betrayal,
    Discovery,
    Crime,
    Gift,
    Travel,
    VillainMove,
    Loss,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct AntagonistProfile {
    pub(crate) name: String,
    pub(crate) role_or_species: String,
    pub(crate) goal: String,
    pub(crate) method: String,
    pub(crate) lair_location_hint: String,
    pub(crate) status: NpcCanonStatus,
    pub(crate) clock_progress: u8, // 0..=4
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct CampaignMilestone {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) situation: String, // "Prep situations, not railroads"
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) location_hint: Option<String>,
    pub(crate) lead_out: String,
    pub(crate) status: MilestoneStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) completed_turn: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) completed_time: Option<WorldTimestamp>,
}

/// Hidden DM Story Bible (never leaked to players or NPC Pass 2).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct CampaignSpine {
    pub(crate) arc_number: u16,
    pub(crate) campaign_title: String,
    pub(crate) genre: df_narrative::story_blueprint::StoryGenre,
    pub(crate) premise: String,
    pub(crate) antagonist: AntagonistProfile,
    pub(crate) central_mystery: String,
    pub(crate) stakes: String,
    pub(crate) act_phase: ActPhase,
    pub(crate) milestones: Vec<CampaignMilestone>,
}

/// Persistent canonical record of every met or named NPC across the entire campaign.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct NpcCanonEntry {
    pub(crate) slug: String,
    pub(crate) name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) aliases: Vec<String>,
    pub(crate) role: String,
    pub(crate) status: NpcCanonStatus,
    pub(crate) last_seen_place_id: String,
    pub(crate) last_seen_place_name: String,
    pub(crate) last_seen_time: WorldTimestamp,
    pub(crate) attitude_toward_party: NpcDisposition,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) promises_or_debts: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) notable_deeds: Vec<String>,
    pub(crate) key_fact: String,
    pub(crate) last_updated_turn: u64,
}

/// Persistent deeds, promises, and reputation for each seated player hero.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct HeroLedgerEntry {
    pub(crate) seat: u64,
    pub(crate) name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) notable_deeds: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) promises_or_debts: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) reputation_tags: Vec<String>,
    pub(crate) last_updated_turn: u64,
}

/// Complete persistent character roster (seated heroes + every met NPC).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct CharacterLedger {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) heroes: BTreeMap<u64, HeroLedgerEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) npcs: Vec<NpcCanonEntry>,
}

/// Single durable, time- and place-stamped entry in the append-only Action Chronicle.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct ActionRecord {
    pub(crate) turn: u64,
    pub(crate) world_time: WorldTimestamp,
    pub(crate) place_id: String,
    pub(crate) place_name: String,
    /// Exact hero names and NPC names who performed or directly witnessed this action.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) actors: Vec<String>,
    /// Concise factual summary (<= 140 chars).
    pub(crate) summary: String,
    pub(crate) outcome: ActionOutcome,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) tags: Vec<ActionTag>,
    /// Pinned milestones, rescues, deaths, betrayals, and pacts resist eviction forever.
    pub(crate) pinned: bool,
}

/// Complete atomic server-only sidecar persisted at `<players_dir>/story-spine.json`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct StorySpineState {
    pub(crate) schema_version: u8,
    pub(crate) spine: CampaignSpine,
    pub(crate) world_clock: WorldClock,
    pub(crate) characters: CharacterLedger,
    pub(crate) action_chronicle: Vec<ActionRecord>,
    pub(crate) pacing: PacingGuard,
}
```

### 3.2 Deterministic Character & Action Relevance Retrieval (Zero Extra LLM Calls, Zero Keyword Heuristics)

So the Storyteller can reference **any** past character deed, promise, place event, or NPC fate from Turn 5 even at Turn 120 without blowing up context size:

1. **`select_relevant_npcs(&characters.npcs, current_place_id, present_npc_names, MAXIMUM_PROMPT_NPCS = 12)`:**
   - Priority 1: Every NPC currently present in `scene_npcs` or whose `last_seen_place_id == current_place_id`.
   - Priority 2: Every NPC with `status` in `{Rescued, Captured, Dead, Hostile, Missing}` or non-empty `promises_or_debts` (prevents anti-retcon breaks like re-trapping Orrin Pike!).
   - Priority 3: Remaining slots filled by highest `last_updated_turn` (most recently interacted).
2. **`select_relevant_actions(&action_chronicle, current_place_id, present_npc_names, MAXIMUM_PROMPT_ACTIONS = 14)`:**
   - Union (deduplicated by `turn`, output sorted chronologically oldest → newest):
     - Up to **6** `pinned == true` records (major rescues, deaths, villain moves, milestones — never fade!).
     - Up to **4** most recent records where **`record.place_id == current_place_id`** (returning to `Wayfarer's Rest` 60 turns later immediately recalls everything the party did there!).
     - Up to **4** most recent records where **`record.actors`** intersects **`present_npc_names`** (meeting `Nell Bracken` or `Orrin Pike` anywhere immediately recalls every past interaction with them!).
     - Fill any remaining slots up to `14` with the most recent chronicle records older than the 16-turn transcript window.
   - Format each entry compactly as one line:
     `"T41 | Day 1 08:40 @ Market Lane | [Silvain, Bram, Orrin Pike] (rescue): Pulled Orrin Pike safely from the sewer grating."`
3. **`hero_deeds` in `build_turn_facts`:**
   - Attach each seated hero's `notable_deeds` (up to 6 most recent), `promises_or_debts`, and `reputation_tags` directly onto `party[*]` in `build_turn_facts` so the Storyteller naturally references specific hero accomplishments and debts.
4. **Epistemic-Safe NPC Memory Hint (`ALPHA-069` compliant):**
   - In `build_npc_epistemic_facts`, automatically append up to **3** past `ActionRecord` summaries where `record.actors` explicitly includes the speaking NPC's exact canonical name/slug (strictly events that NPC personally participated in!), stamped with `Day N HH:MM @ Place`. An NPC remembers the party pulling them out of a sewer 40 turns ago while remaining 100% blind to actions the party took elsewhere!

### 3.3 Anti-Retcon Guard & Lifecycle

- **Fresh Free Roam Opening (`open_opening_scene`):** Spawns a bounded background Tokio task (`owned` on `DmSessionHandle`, aborted on stop/drop) calling `bootstrap_campaign_spine` via `text.storyteller_route()` (`gpt-6.2-sol`) using party heroes, `SessionZeroConstraints`, and seeded `WorldAtlas`. **0 ms added to opening transition.** If Turn 1 arrives before completion, awaits up to `6s` (`SPINE_TURN_WAIT_CAP`), then proceeds fail-safely and attaches on Turn 2.
- **Retroactive Live-Session Upgrade (`resume_from_checkpoint`):** When `story-spine.json` is absent and `checkpoint.turn_number > 0` (e.g. upgrading live `session=13701670`), spawns `bootstrap_retroactive_spine` fed with the last 40 `heard` lines, `story_leads`, `scene_npcs`, `WorldAtlas`, and `party` to crystallize the ongoing story, `WorldClock`, `CharacterLedger`, and `ActionChronicle` without retconning anything.
- **Story Mode Zero-Cost Reuse:** `StorySpineState::from_plotted_story(&Story)` projects `story.json` at `$0 / 0 ms`, giving Story mode identical `WorldClock`, `CharacterLedger`, `ActionChronicle`, `PacingGuard`, and `seat_asks`.
- **Arc Rollover ("Season 2"):** Once `act_phase == Resolution` and all milestones are `Completed | Bypassed`, after 2 epilogue turns, archives a 2-record pinned summary into `action_chronicle`, keeps `world_clock` and `characters` (all allies/enemies/debts/deeds persist!), increments `arc_number += 1`, and bootstraps the next arc in the background.
- **Anti-Retcon Guard:** Transitioning an NPC from `Rescued -> Captured` or `Dead -> Alive` requires a non-empty `transition_reason` in `NpcCanonUpdate` and auto-appends a `pinned: true` `ActionRecord` (`VillainMove`). Listing a `Dead` NPC as a live `scene_npc` without a transition emits `NARRATIVE canon_contradiction_detected` and triggers attempt-1 corrective retry.

---

## 4. Pillar 3: Dedicated High-Quality Storyteller Model Route (`DF_TEXT_STORYTELLER_MODEL` → `gpt-6.2-sol`)

### 4.1 Model Routing Separation (`crates/df-table-host/src/text.rs`)

Currently `ask_storyteller_turn` (`turn_loop.rs:3068`) calls `text.persona_route(None)`, which defaults to `DEFAULT_IDENTITY_MODEL` (`gpt-6-luna`) on OpenAI Responses. Add a dedicated Storyteller route so frontier prose/reasoning upgrades **only** where story quality matters, while fast helper tasks stay cheap and snappy:

```rust
// crates/df-table-host/src/text.rs
/// Environment variable overriding the model for autonomous Storyteller turns, Campaign Spine
/// synthesis, and Story plotting. Defaults to [`DEFAULT_STORYTELLER_MODEL`] (`gpt-6.2-sol`) on
/// the OpenAI Responses backend; on Codex CLI, falls back to `DF_TEXT_CODEX_MODEL` or Codex's own
/// default unless `DF_TEXT_STORYTELLER_MODEL` is explicitly set.
pub const STORYTELLER_MODEL_VARIABLE: &str = "DF_TEXT_STORYTELLER_MODEL";

/// Default frontier story-writing model on OpenAI Responses (`ALPHA-156`).
pub const DEFAULT_STORYTELLER_MODEL: &str = "gpt-6.2-sol";
```

Extend `TextRuntime`:
- Add field `storyteller_model: Option<String>` read from `STORYTELLER_MODEL_VARIABLE` in `TextRuntime::from_environment` (alongside `PERSONA_MODEL_VARIABLE`).
- Add builder `pub fn with_storyteller_model(mut self, model: Option<String>) -> Self`.
- Add method `pub fn storyteller_route(&self) -> Result<Arc<TextRoute>, ModelCause>`:
  - If `self.storyteller_model` is `Some(m)` → `self.route_for_model(m)`.
  - Else on `BackendChoice::Responses(_)` → `self.route_for_model(DEFAULT_STORYTELLER_MODEL)` (`gpt-6.2-sol`).
  - Else (`BackendChoice::Codex(_)`, `Fixture`, `Scripted`) → falls back cleanly to `self.persona_route(None)` so Codex CLI / test doubles are never passed an API-only model name!
- Expose `storyteller_model` and `storyteller_profile` on `TextStatus` so operators can verify the active model at startup (`TEXT runtime ... storyteller_profile=openai:gpt-6.2-sol`).

### 4.2 Call-Site Routing Matrix & Tariff Coverage

| Call Site | Route Method | Default Model (Responses) | Why |
| :--- | :--- | :--- | :--- |
| `ask_storyteller_turn` (`turn_loop.rs`) | `text.storyteller_route()` | **`gpt-6.2-sol`** | Core narration, canon adherence, pacing, per-seat `Act` cards, world-clock judgment |
| `bootstrap_campaign_spine` & `bootstrap_retroactive_spine` (`story_spine.rs`) | `text.storyteller_route()` | **`gpt-6.2-sol`** | One-time hidden story bible, antagonist motive, 4–6 flexible milestones |
| `NarrativeDirector::plot_in_background` (`narrative.rs`) | `text.storyteller_route()` (update `NARRATIVE_PLOT_MODEL` default to `"gpt-6.2-sol"`) | **`gpt-6.2-sol`** | Pre-session 3-scene Story mode plotting |
| `generate_npc_dialogue_bounded` (`turn_loop.rs` Pass 2) | `text.persona_route(None)` *(unchanged)* | `gpt-6-luna` | Ultra-fast 1–2 sentence epistemically isolated NPC speech |
| `EncounterSpec` / `judge_look` / `check_judge` / identity | `text.persona_route(None)` / `identity_profile()` *(unchanged)* | `gpt-6-luna` | Low-latency structured classification |

**Billing & Tariff Alignment (`content/pricing.json` + `crates/df-commerce/src/margin.rs`):**
- `df-commerce/src/margin.rs:180` already matches `normalized.ends_with("-sol")` at `$2.00` input / `$0.10` cached input / `$10.00` output per 1M tokens.
- Explicitly add `"gpt-6.2-sol"` rows (`text_input`, `text_cached_input`, `text_cache_write`, `text_output`) in `content/pricing.json` and a dedicated unit test in `df-commerce/src/margin.rs` confirming exact billing for `gpt-6.2-sol`.
- Add `DF_TEXT_STORYTELLER_MODEL=gpt-6.2-sol` (optional explicit pin) to `deploy/demo/compose.alpha.yml` / `.env` documentation so operators can swap models cleanly without a Rust rebuild.

---

## 5. Strict Separation of Macro Clues vs. Scene Micro-Details

Replace flat `story_lead_update: Option<String>` on `StorytellerTurn` with a strict closed-schema `lead_update: Option<StoryLeadUpdate>` (zero keyword heuristics):

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum LeadScope {
    /// Durable mystery, villain, suspect, faction, secret location, or quest-artifact clue.
    MacroPlot,
    /// Ephemeral single-room tactical/mechanical detail (lock peg, hinge, slack loop, cuff hook).
    TacticalDetail,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum LeadAction {
    Add,
    Update,
    Resolve,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct StoryLeadUpdate {
    pub(super) scope: LeadScope,
    pub(super) action: LeadAction,
    pub(super) lead_key: String, // stable snake_case key (ALPHA-116 / ALPHA-125 compatible)
    pub(super) title: String,    // <= 48 chars
    pub(super) summary: String,  // <= 180 chars
}
```

**Deterministic Routing Gate (`turn_loop.rs`):**
- **`LeadScope::TacticalDetail`:** NEVER added to `state.story_leads` or TV/Phone Clue Board. Appended solely to `current_room.state_changes` (ephemeral room detail that clears when leaving the room) and logged as `NARRATIVE lead_filtered_tactical key=...`.
- **`LeadScope::MacroPlot`:** Checks `PersistedCluesState::is_dismissed` (`ALPHA-126`):
  - `Add | Update`: upserts in place by `lead_key` (never spawns 6 duplicate cards for one chest), syncing `clues-state.json` and TV/Phone `SceneChange::Clues`.
  - `Resolve`: sets `ClueNote::worked_out = true` so players see the clue checked off on the Clue Board while excluding it from the active mystery prompt window.
- **Bounded Prompt Window:** Storage retains up to `MAXIMUM_STORY_LEADS = 64` (`ALPHA-135`), while `build_turn_facts` forwards only the top **`12` unresolved `MacroPlot` leads**.

---

## 6. Anti-Micro-Stalling Pacing Contract (`PacingGuard`)

Persisted inside `StorySpineState::pacing` (`<players_dir>/story-spine.json`) so container restarts never reset stall counters:

```rust
pub(crate) const OBSTACLE_MAX_CHECKS: u8 = 2;
pub(crate) const OBSTACLE_MAX_TURNS: u8 = 3;
pub(crate) const ROOM_STALL_TURN_THRESHOLD: u16 = 4;
pub(crate) const WORLD_MOVE_COOLDOWN_TURNS: u64 = 3;

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct PacingGuard {
    pub(crate) turns_in_current_place: u16,
    pub(crate) turns_since_milestone_advance: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) active_obstacle_key: Option<String>,
    pub(crate) checks_on_current_obstacle: u8,
    pub(crate) turns_on_current_obstacle: u8,
    pub(crate) last_world_move_turn: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PacingDirective {
    Normal,
    ResolveObstacleNow,
    InjectWorldMove,
}
```

**Deterministic Rules:**
1. **Pure Evaluation (`PacingGuard::directive(current_turn)`):**
   - `ResolveObstacleNow` when `active_obstacle_key.is_some()` AND (`checks_on_current_obstacle >= 2` OR `turns_on_current_obstacle >= 3`).
   - `InjectWorldMove` when `turns_in_current_place >= 4` AND `turns_since_milestone_advance >= 4` AND `current_turn >= last_world_move_turn + 3`.
   - Otherwise `Normal`.
2. **Decisive Roll Rule (Nat 20 or Beat-DC-by-5+):** In `build_post_roll_action_text`, when `d20 == 20 || total >= dc + 5`, inject an explicit **Decisive Breakthrough** directive resolving the entire obstacle in **1 check** with full payoff (zero nested sub-obstacles).
3. **Fail-Forward on Cap (`planning/narrative-engine.md`):** Failing on check 2 resolves the obstacle with a costly forward complication (noise draws guards, tool snaps leaving a trail, antagonist clock ticks) — never a dead-end retry loop.
4. **Hard Attempt-1 Backstop (`ask_storyteller_turn`):** When `directive == ResolveObstacleNow`, if attempt 1 STILL returns `roll_request.is_some()` on the *same* `active_obstacle_key`, reject with `TurnParseError::ObstacleStallCapExceeded` and run the single corrective retry (`ALPHA-087`) instructing `roll_request: null`, `active_obstacle_key: null`, decisive resolution now.
5. **World-Move Escalation (`InjectWorldMove`):** Instructs the Storyteller to inject an unmistakable external push (NPC bursts in, villain agent strikes, dusk bell tolls, clear trail to next milestone place) and set `spine_delta.world_move_injected: true`.

---

## 7. Per-Seat Contextual `Act` Suggestions (`ALPHA-111`)

### 7.1 Closed Schema & `SeatTalk::ask_per_seat`

Add `seat_asks: Vec<SeatAskDraft>` to `StorytellerTurn` while keeping `prompt_for_party` and `suggested_actions` as completely role-neutral fallbacks (zero hero proper names):

```rust
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SeatAskDraft {
    pub(super) seat: u64,
    pub(super) prompt: String,
    pub(super) suggested_actions: Vec<SuggestedLine>, // validated 1..=3 items
}
```

Add `SeatTalk::ask_per_seat(&mut self, seat_asks: Vec<(u64, Asking)>) -> u64` in `crates/df-table-host/src/seat/talk.rs`:
- Allocates **one shared `party_ask_id`** so `answer_for_party` (`talk.rs:569`), `answered_of`, and `exchange_interruption_reason` (`turn_loop.rs:3231`) preserve exact single-winner party-ask cancellation with **zero changes to `df-playground` WASM**.
- Inserts each seat's tailored `SeatAsk { id: party_ask_id, kind, prompt, cards, note }` into `self.asks.insert(seat, ask)`.
- **Self-Reference Hygiene (`resolve_seat_asks`):** Drops any card whose `line` refers to that seat's *own* `hero.name` in 3rd-person (pure structural identity check, matching `resolve_exchange_target`), falling back cleanly to the role-neutral `suggested_actions` for missing cards/seats.
- **Checkpoint Persistence (`seat/live_state.rs`):** Add backward-compatible `active_seat_asks: BTreeMap<u64, PersistedSeatAsk>` to `LiveSessionCheckpoint` (`#[serde(default, skip_serializing_if = "BTreeMap::is_empty")]`) and restore via `talk.ask_per_seat(...)` on restart. Forward-compatible with `ALPHA-098` split-party clusters.

---

## 8. Exact Closed JSON Schemas & `build_turn_facts` Layout

### 8.1 `campaign_spine_bootstrap` Strict JSON Schema

```json
{
  "type": "object",
  "additionalProperties": false,
  "required": [
    "campaign_title", "genre", "premise", "antagonist", "central_mystery",
    "stakes", "act_phase", "starting_clock", "milestones", "npc_canon", "initial_actions"
  ],
  "properties": {
    "campaign_title": { "type": "string" },
    "genre": { "type": "string", "enum": ["mystery", "romance", "heist", "quest", "intrigue", "survival", "comedy", "drama"] },
    "premise": { "type": "string" },
    "antagonist": {
      "type": "object",
      "additionalProperties": false,
      "required": ["name", "role_or_species", "goal", "method", "lair_location_hint"],
      "properties": {
        "name": { "type": "string" },
        "role_or_species": { "type": "string" },
        "goal": { "type": "string" },
        "method": { "type": "string" },
        "lair_location_hint": { "type": "string" }
      }
    },
    "central_mystery": { "type": "string" },
    "stakes": { "type": "string" },
    "act_phase": { "type": "string", "enum": ["hook", "investigation", "escalation", "climax", "resolution"] },
    "starting_clock": {
      "type": "object",
      "additionalProperties": false,
      "required": ["day", "hour", "minute", "weather"],
      "properties": {
        "day": { "type": "integer" },
        "hour": { "type": "integer" },
        "minute": { "type": "integer" },
        "weather": { "type": "string" }
      }
    },
    "milestones": {
      "type": "array",
      "items": {
        "type": "object",
        "additionalProperties": false,
        "required": ["id", "title", "situation", "location_hint", "lead_out", "status"],
        "properties": {
          "id": { "type": "string" },
          "title": { "type": "string" },
          "situation": { "type": "string" },
          "location_hint": { "anyOf": [{ "type": "null" }, { "type": "string" }] },
          "lead_out": { "type": "string" },
          "status": { "type": "string", "enum": ["pending", "active", "completed", "bypassed"] }
        }
      }
    },
    "npc_canon": {
      "type": "array",
      "items": {
        "type": "object",
        "additionalProperties": false,
        "required": ["name", "role", "status", "last_seen_place", "attitude_toward_party", "key_fact"],
        "properties": {
          "name": { "type": "string" },
          "role": { "type": "string" },
          "status": { "type": "string", "enum": ["alive", "rescued", "captured", "hostile", "dead", "fled", "missing", "unknown"] },
          "last_seen_place": { "type": "string" },
          "attitude_toward_party": { "type": "string", "enum": ["allied", "friendly", "neutral", "wary", "hostile"] },
          "key_fact": { "type": "string" }
        }
      }
    },
    "initial_actions": {
      "type": "array",
      "items": {
        "type": "object",
        "additionalProperties": false,
        "required": ["place_name", "actors", "summary", "outcome", "tags", "pinned"],
        "properties": {
          "place_name": { "type": "string" },
          "actors": { "type": "array", "items": { "type": "string" } },
          "summary": { "type": "string" },
          "outcome": { "type": "string", "enum": ["success", "failure", "mixed", "discovery", "combat", "social", "travel"] },
          "tags": {
            "type": "array",
            "items": { "type": "string", "enum": ["milestone", "rescue", "combat", "promise", "betrayal", "discovery", "crime", "gift", "travel", "villain_move", "loss"] }
          },
          "pinned": { "type": "boolean" }
        }
      }
    }
  }
}
```

### 8.2 `storyteller_turn` Delta Extensions (`turn_loop.rs`)

Add six fields to `storyteller_turn_schema()` (replacing flat `story_lead_update` with `lead_update`):

1. **`time_advance_minutes`** (`integer`, clamped `0..=480` in Rust).
2. **`weather_update`** (`anyOf: [null, string]`, null unless weather genuinely shifted).
3. **`lead_update`** (`anyOf: [null, StoryLeadUpdate]`).
4. **`active_obstacle_key`** (`anyOf: [null, string]`).
5. **`spine_delta`** (`anyOf: [null, CampaignSpineDelta]`):
   - `act_phase`: `anyOf: [null, ActPhase]`
   - `antagonist_clock_delta`: `integer` (`-1 | 0 | 1`)
   - `milestone_updates`: `[{ "id": string, "status": MilestoneStatus }]`
   - `npc_updates`: `[{ "name": string, "replaces_name": string|null, "role": string|null, "status": NpcCanonStatus, "last_seen_place": string, "attitude_toward_party": NpcDisposition, "add_promise_or_debt": string|null, "add_deed": string|null, "key_fact": string, "transition_reason": string|null }]`
   - `hero_updates`: `[{ "seat": integer, "add_deed": string|null, "add_promise_or_debt": string|null, "add_reputation_tag": string|null }]`
   - `action_record`: `anyOf: [null, { "actors": [string], "summary": string, "outcome": ActionOutcome, "tags": [ActionTag], "pinned": boolean }]`
   - `world_move_injected`: `boolean`
6. **`seat_asks`** (`array` of `SeatAskDraft`: `{ seat, prompt, suggested_actions: [{ label, line }] }`).

### 8.3 Cache-Friendly `build_turn_facts` Field Order

Put slow-changing `session_zero` and `campaign_spine_dm_only` core FIRST so OpenAI Responses prompt caching achieves >80% prefix cache hit rates on `gpt-6.2-sol`:

1. `session_zero`
2. `campaign_spine_dm_only` (static arc core: `title`, `genre`, `premise`, `antagonist`, `central_mystery`, `stakes`, `act_phase`, `milestones`)
3. `world_time` (`day`, `clock`, `period`, `weather`) + `current_place` (`place_id`, `place_name`, `region`)
4. `character_ledger` (`npc_canon`: up to 12 relevant/present/major NPCs stamped with status, last place + time, attitude, promises/debts, key fact)
5. `relevant_action_history` (up to 14 chronological stamped lines `T<n> | Day <d> <HH:MM> @ <Place> | [<actors>]: <summary>`)
6. `pacing` (`turns_in_current_place`, `turns_since_milestone_advance`, `active_obstacle_key`, `checks_on_current_obstacle`, `turns_on_current_obstacle`, `directive`)
7. `adventure` (`active_leads`: top 12 unresolved `MacroPlot` leads only)
8. `atlas_context`, `current_room`, `party` (with per-hero `notable_deeds`, `promises_or_debts`, `reputation_tags`), `scene_npcs`, `recent_rolls`, `recent_transcript` (last 16 lines), `incoming_action`.

---

## 9. Token Budget, Prompt Caching & Cost Impact

| Component Added to `build_turn_facts` | Hard Rust Bound | Typical Tokens | Worst-Case |
| :--- | :--- | ---: | ---: |
| `campaign_spine_dm_only` core + 4–6 milestones | `premise`/`mystery` ≤ 220 ch; `lead_out` omitted for completed beats | ~185 tok | ~240 tok |
| `world_time` + `current_place` | Fixed compact JSON | ~28 tok | ~35 tok |
| `character_ledger.npc_canon` + per-hero `notable_deeds` | Max 12 projected NPCs + max 6 deeds/hero | ~165 tok | ~225 tok |
| `relevant_action_history` | Max 14 stamped lines × ≤ 140 ch | ~165 tok | ~220 tok |
| `pacing` object | Fixed 6 fields | ~35 tok | ~40 tok |
| Savings from filtering tactical micro-leads (`active_leads` ≤ 12) | Removes micro-step spam | -45 tok | -60 tok |
| **Net Input Overhead per Turn** | **Bounded & >80% prompt-cached** | **~533 tok** | **~700 tok** |

**Pricing on `gpt-6.2-sol` (`$2.00` uncached in / `$0.10` cached in / `$10.00` out per 1M tokens):**
- Added ~533 cached input tokens = **`$0.00005` / turn** (negligible).
- Typical full Storyteller turn on `gpt-6.2-sol` (~3,500 cached in + ~700 uncached in + ~650 out) ≈ **`$0.0082` / turn** (~$0.25 for a 30-turn hour).
- One-time `campaign_spine_bootstrap` call ≈ **`$0.012` / session**.
- Eliminating 6–8 wasted micro-stalling turns per scene saves 6–8 full turns + 6–8 ElevenLabs TTS clips + 1–2 redundant scene plates = **net savings of `$0.40–$1.20+` per session** alongside frontier-grade narrative coherence!

---

## 10. Observability & Audit Events

- `NARRATIVE spine_bootstrap_started mode=<opening|retroactive|arc_rollover> model=<profile> seats=<n>`
- `NARRATIVE spine_bootstrap_ready arc=<n> title=<title> genre=<genre> milestones=<n> npcs=<n> actions=<n>`
- `NARRATIVE spine_bootstrap_failed reason=<insufficient_pool|timeout|parse|no_text>` (fail-open; retries lazily next turn)
- `NARRATIVE world_clock_advanced day=<d> time=<HH:MM> period=<p> delta_mins=<m> period_changed=<bool>`
- `NARRATIVE spine_delta_applied phase=<p> clock=<0..4> milestones=<n> npc_updates=<n> hero_updates=<n> action_logged=<bool> world_move=<bool>`
- `NARRATIVE canon_npc_transition name=<name> from=<status> to=<status> reason=<reason>`
- `NARRATIVE canon_contradiction_detected speaker=<name> canon_status=<status>`
- `NARRATIVE lead_filtered_tactical key=<key> title=<title>`
- `NARRATIVE lead_upserted action=<add|update|resolve> key=<key> active_count=<n>`
- `NARRATIVE pacing_directive turn=<n> directive=<normal|resolve_obstacle_now|inject_world_move> room_turns=<n> obstacle=<key|none> checks=<n>`
- `NARRATIVE pacing_obstacle_cap_hit obstacle=<key> checks=<n> attempt=<1|2>`
- `NARRATIVE seat_asks_posted ask=<id> seats=<n> tailored=<n> fallback=<n>`

---

## 11. Engineering Implementation Brief (`v0.6.6`)

An engineering subagent can execute the full rollout cleanly across these exact files:

| Step | Files | Concrete Deliverables & Verification |
| :--- | :--- | :--- |
| **1. Model Route & Pricing** | `crates/df-table-host/src/text.rs`, `crates/df-commerce/src/margin.rs`, `content/pricing.json`, `crates/df-table-host/src/narrative.rs` | Add `STORYTELLER_MODEL_VARIABLE` (`DF_TEXT_STORYTELLER_MODEL`), `DEFAULT_STORYTELLER_MODEL` (`"gpt-6.2-sol"`), `TextRuntime::with_storyteller_model`, `TextRuntime::storyteller_route()` (safe fallback on Codex/Scripted), `TextStatus` fields, explicit `gpt-6.2-sol` rows in `content/pricing.json`, update `NARRATIVE_PLOT_MODEL` to `"gpt-6.2-sol"`. Verify unit tests in `text.rs` & `margin.rs`. |
| **2. `story_spine` Module** | `crates/df-table-host/src/narrative/story_spine.rs` *(new)* | Implement `StorySpineState`, `CampaignSpine`, `WorldClock`, `DayPeriod`, `WorldTimestamp`, `CharacterLedger`, `NpcCanonEntry`, `HeroLedgerEntry`, `ActionRecord`, `PacingGuard`, `PacingDirective`, `CampaignSpineDelta`, `CAMPAIGN_SPINE_INSTRUCTION`, `campaign_spine_bootstrap_schema()`, `bootstrap_campaign_spine()`, `bootstrap_retroactive_spine()`, `StorySpineState::from_plotted_story()`, `apply_spine_turn_updates()`, `select_relevant_npcs()`, `select_relevant_actions()`, and atomic load/save/clear (`<players_dir>/story-spine.json`). Verify unit tests for clock rollover, pinned eviction, relevance retrieval, anti-retcon guard, and worst-case token ceiling. |
| **3. Narrative Lifecycle & Scene Plates** | `crates/df-table-host/src/narrative.rs`, `crates/df-table-host/src/narrative/scene_plate.rs`, `crates/df-table-host/src/battle_session.rs` | Spawn background bootstrap in `open_opening_scene` (`FreeRoam`), `from_plotted_story` in `Story` mode, and load-or-retroactive-bootstrap in `resume_from_checkpoint`; thread `WorldClock` into `RoomPlatePromptInput` / `build_turn_plate_prompt_with_conditions` (marking cached plate dirty on `DayPeriod` change) and into `battle_session` lighting hints. |
| **4. Turn Loop, Lead Gate & `PacingGuard`** | `crates/df-table-host/src/narrative/turn_loop.rs` | Switch `ask_storyteller_turn` to `text.storyteller_route()` (leaving Pass-2 `generate_npc_dialogue_bounded` on `text.persona_route(None)`); inject `campaign_spine_dm_only`, `world_time`, `current_place`, `character_ledger`, `relevant_action_history`, and `pacing` into `build_turn_facts`; inject `world_time` + NPC-participated deeds ONLY into `build_npc_epistemic_facts` (test-assert zero hidden spine keys!); wire `lead_update` (`MacroPlot` vs `TacticalDetail`), `PacingGuard`, Nat-20/beat-by-5+ breakthrough rule, and Attempt-1 `ObstacleStallCapExceeded` retry. |
| **5. Per-Seat `Act` Suggestions (`ALPHA-111`)** | `crates/df-table-host/src/seat/talk.rs`, `crates/df-table-host/src/seat/live_state.rs`, `crates/df-table-host/src/narrative/turn_loop.rs` | Add `SeatTalk::ask_per_seat`, `SeatAskDraft` + `resolve_seat_asks` (with self-reference hygiene & role-neutral fallback), `PersistedSeatAsk` + `active_seat_asks` on `LiveSessionCheckpoint`, and clear `story-spine.json` in `clear_checkpoint`. |
| **6. Docs, Gates & Acceptance** | `planning/built-interfaces.md`, `Cargo.toml` (`v0.6.6` minor bump) | Update `built-interfaces.md`; run `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, targeted `df-table-host` + `df-commerce` test suites; live playtest 30+ turn multi-player Free Roam confirming: (a) `gpt-6.2-sol` active on Storyteller turns, (b) `WorldClock` advances across hours and shifts scene-plate lighting, (c) rescued NPCs & hero deeds from Turn 5 remain accurate at Turn 40+, (d) Clue Board has zero lockpick micro-steps, (e) obstacles resolve in ≤ 2 checks (1 on Nat 20), and (f) every seat gets distinct hero-specific 1st-person `Act` cards. |

# AI Party Companions ("AI Friends") (`ALPHA-118`)

> Architecture & phased implementation plan for letting 1–2 human players fill open seats (up to a 4–6 hero party) with AI party companions who obey human orders, respect player agency, appear consistently on TV scene plates, and fight automatically in 3D tactical combat.

## 1. Seat & Lobby Model (Extend Existing Surfaces — Zero Parallel Copies)

- **Server (`crates/df-table-host/src/seat/book.rs`):**
  - Extend `Holder`: `Guest | Friend { profile: u64 } | AiCompanion { archetype: CompanionArchetype }` (with `is_ai_companion()` / `is_human()`).
  - Closed `CompanionArchetype` (SRD 5.2.1 only, zero WotC Product Identity): `FrontlineFighter`, `HealerCleric`, `ScoutRogue`, `ArcaneWizard`, `WildRanger`, `OathPaladin`.
  - Closed `CompanionStance`: `Balanced | Guard | FocusTarget | ConserveSpells | HealFirst`.
  - Optional `SeatRecord.companion: Option<CompanionMeta>` (`stance`, `focus_target`, `voice_gender`, `standing_order`).
  - Server-only CSPRNG `KeyHash::random()` (never sent to browsers) + `HeroOwner::Companion` (keeps personal human hero libraries uncluttered).
- **Wire (`crates/df-playground/src/seat/wire.rs`, `path.rs`):**
  - Extend `PlayerKind` with `AiCompanion`; add `kind` + `companion_stance` to `TablePlayer` and `is_ai_companion` to `SeatHeroProfile`.
  - Host-only routes: `POST /play/seat/host/companion/add`, `/fill`, `/remove`, `/stance`.
- **Auto-Build (`crates/df-table-host/src/creation/desk.rs`):**
  - Generalize `seed_starter_build` into production `seed_companion_build` creating a locked `Ready` SRD 5.2.1 hero sheet, `HeroVitals`, starting `InventoryBook` gear, stock reference portrait (`$0` instant join), and distinct gender-matched voice.
- **Core Invariants:**
  1. `seat/presence.rs::sweep` skips `Holder::AiCompanion` seats so they never mark Away/Left.
  2. AI companion seats stay auto-`Ready` across `reconcile_lobby` / `reopen_for_next` so they never block `Start`.
  3. Split `all_party_seat_ids` (humans + AI: `party`, `roll_request`, `collect_seated_hero_visuals`, `battle_session`) vs `human_seat_ids` (humans only: `next_line`, `talk.ask`, `pending_chronicle`) so AI companions never stall human turns.
  4. Never eligible for Host privileges (`take_host`/`claim_host`).
  5. When a real human joins a full `Gathering` lobby, automatically evict the highest-numbered AI companion seat to make room (`SEAT ai_companion_replaced`).

## 2. Tabletop Orders & Human Agency (`turn_loop.rs`)

- Enrich `PartyHeroSnapshot` with `controller: "human" | "ai_companion"`, `archetype`, `stance`, `voice_gender`, and persisted `standing_order`.
- Add ONE nullable closed-schema `companion_beat` field (`seat`, `reason: direct_order | directly_addressed | tactical_cue`, `action_summary`, `line`, `standing_order`) to `StorytellerTurn` (`$0` extra LLM calls, `0ms` extra latency, zero keyword matching).
- Server-enforced invariants:
  - `companion_beat.seat` MUST belong to an `AiCompanion` seat (reject/strip if human).
  - `DirectOrder` / `DirectlyAddressed` always honored; unprompted `TacticalCue` rate-limited (`turns_since_companion_cue >= 3` and suppressed when `npc_speech` is present).
  - Prompt rule: loyal teammates obey explicit human orders in `<= 20` words and NEVER make moral, story, diplomatic, travel, or loot decisions on behalf of humans.
  - Ordered checks (e.g. *"Vex, check that chest for traps"*) emit `roll_request` for the companion's seat and resolve immediately via `CheckRoutes::resolve_narrative_roll` with real SRD dice on TV.
  - Distinct voice synthesis (`speak_as_with_gender`) + SAM3 `CueKind::Speaking` highlight (`present_companion_speech`).

## 3. Zero-Friction 3D Tactical Combat (`df-battle`)

- `battle_session.rs` already hydrates `sheet_file(app, seat)` and `HeroBattleState` for `1..=6` and writes back HP/slots/ammo after combat.
- Filter `seat_actors` to **human seats only**: every AI companion hero remains unclaimed by any phone and automatically executes `assets/battle/scripts/tactics.lua` + `styles.lua` (2024 5e class tactics)!
- **Phase 3 Tactical Stances:** Push `battle.stances` ECS resource on launch and via host-signed `POST /battle/stances/{level}` (`Timeline::ResourceWrite` for deterministic replays) so `tactics.lua` honors `guard`, `focus_target`, `conserve_spells`, and `heal_first`.

## 4. Phased Implementation Plan

1. **Phase 1 (MVP):** `Holder::AiCompanion`, `seed_companion_build`, `presence::sweep` exemption, `human_seat_ids` vs `all_party_seat_ids`, human auto-eviction in Gathering lobby, `battle_session` `seat_actors` filter, Host `"Fill party to 4"` / `"Add AI companion"` / `"Remove"` lobby UI.
2. **Phase 2 (Tabletop Orders & Voice):** `companion_beat` closed schema in `turn_loop.rs`, `standing_order` persistence in `live-state.json`, automatic SRD rolls on ordered companion actions, `speak_as_with_gender` + SAM3 highlight, anti-chatter cooldown.
3. **Phase 3 (Live Tactical Stances):** Host in-game stance pills (`#phone-host-controls`) + `battle.stances` ECS resource + `assets/battle/scripts/tactics.lua` stance scoring & Lua tests.

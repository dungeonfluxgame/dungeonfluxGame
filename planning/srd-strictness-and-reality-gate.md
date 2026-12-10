# SRD 5.2.1 Strictness & Reality-Gate Architecture

Date: 2026-12-10
Status: Active implementation specification governing Layers 1–4 (tabletop / narrative host) and the Layer 5 contract (3D tactical combat).

## Core Architectural Invariants

1. **Zero Keyword / Word-List Matching for Gameplay Decisions:**
   - Every player-intent classification, physical/social feasibility ruling, and post-narration authority check uses a closed-schema Jev JSON classification validated deterministically in Rust against closed enums, scene IDs, and pure `df-rules` SRD 5.2.1 mechanics.
   - String matching is restricted strictly to protocol tokens, structured catalog IDs, file formats, and CLI grammar (Owner decision 2026-11-07).
2. **Server-Authoritative State & Rules:**
   - The server owns all character vitals, live inventory (`BagView`), spell slots, concentration, exhaustion, conditions, rest cooldowns, Influence lockouts, combat resolution, and dice draws.
   - Clients and LLM narrators never invent items, currency, spells, kills, teleports, or dice outcomes.
3. **SRD 5.2.1 (CC-BY-4.0) Purity & Legal Guardrails:**
   - All rules, equipment, spells, conditions, and stat blocks derive strictly from the System Reference Document 5.2.1 (`SRD 5.2.1`, Creative Commons Attribution 4.0 International) and original content.
   - Zero Wizards of the Coast Product Identity (no Beholder, Mind Flayer / Illithid, Displacer Beast, Forgotten Realms, Eberron, Ravenloft, Strahd, Vecna, etc.).
   - Keep all narration and prompts free of sexually explicit or NSFW content; use "Storyteller" or "Game Master" in user-facing copy.
   - Required verbatim CC-BY-4.0 attribution notice:
     > This work includes material from the System Reference Document 5.2.1 ("SRD 5.2.1") by Wizards of the Coast LLC, available at https://www.dndbeyond.com/srd. The SRD 5.2.1 is licensed under the Creative Commons Attribution 4.0 International License, available at https://creativecommons.org/licenses/by/4.0/legalcode.

---

## Layer 1 — Closed-Schema Intent Classification (`crates/df-table-host/src/persona/intent.rs`)

- **Closed `IntentKind` Enum:**
  - Exploration & social: `Move`, `Look`, `Talk`, `Trade`, `Act`, `Ask`, `Done`, `Clarify`
  - Rules-gated actions:
    - `Cast` — spellcasting (cantrips, leveled spells, rituals) routed to Layer 2 spell validation.
    - `Attack` — hostile physical/weapon strike routed to Layer 2 attack/battle authority.
    - `Rest` — Short Rest or Long Rest routed to Layer 2 vitals & cooldown authority.
    - `MetaOrInjection` — out-of-character prompt injection, system-prompt override, meta-rule dictation, or cheat attempt; never executes as an action and never chains follow-ons (`then` must be empty).
- **Outcome Dictation Guard (`asserts_outcome: bool`):**
  - Jev flags `asserts_outcome: true` whenever the player's line dictates a mechanical outcome (e.g., declaring a kill, automatic success, loot gain, or forced NPC compliance) rather than declaring an attempt.
  - Downstream gates strip outcome dictation and evaluate only the attempted deed.
- **Safe Fallback (`Intent::fallback()`):**
  - Returns `IntentKind::Clarify` (never `IntentKind::Act`) with a neutral clarifying question so malformed or repeatedly rejected classifications never bypass Layer 2/3 validation.

---

## Layer 2 — Deterministic Pre-Gate, Vitals & Economy Authority

### 2.1 Deterministic Pre-Gate (`crates/df-table-host/src/rules_gate.rs`)

Runs **before** any dice roll or narration:

1. **Meta / Injection & Fallback Rejection:**
   - `IntentKind::MetaOrInjection` -> `GateDecision::Reject(GateRejection::MetaOrInjection)` with an in-fiction refusal / clarification.
   - `IntentKind::Clarify` -> `GateDecision::Reject(GateRejection::ClarifyRequired)` so unparsed input never triggers world mutation.
2. **Live `BagView` Equipment Authority (Not Static `CheckSheet`):**
   - Weapons (excluding `unarmed_strike`), ranged ammunition (`arrow`, `bolt`, `sling-bullet`, `blowgun-needle`, `firearm-bullet`), tools, and costly Material spell components are checked against the hero's live `BagView`.
   - **Non-Proficient Armor Lockout (SRD 5.2.1 p. 92):** If the hero carries/wears catalog armor whose category (`LightArmor`, `MediumArmor`, `HeavyArmor`, `Shield`) is not in `HeroSheet::armor_training`, spellcasting is deterministically rejected (`NonProficientArmorSpellLockout`), and STR/DEX D20 tests incur Disadvantage.
3. **Spellcasting Gate (`IntentKind::Cast`):**
   - Intercepts free-form casting through `df_rules::hero::plan_cast_from` + live `HeroVitals`:
     - Verifies caster status, catalog spell, known/prepared/ritual eligibility, slot availability (`HeroVitals::slots_left`), feature free-use availability, incapacitation lockout, non-proficient armor lockout, and costly Material components in `BagView`.
     - Concentration (SRD 5.2.1 p. 105, 178): records `concentrating_on`; casting a new Concentration spell replaces the prior one; dropping to 0 HP or gaining an incapacitating condition (`Incapacitated`, `Paralyzed`, `Petrified`, `Stunned`, `Unconscious`) ends Concentration.
4. **Hostile Attack Gate (`IntentKind::Attack`):**
   - Hostile deeds targeting living scene NPCs are never resolved by free narration.
   - Forces `GateDecision::RequireAttackRoll { target, weapon, escalate_to_battle: true }` after verifying target presence, incapacitation, and live weapon + ammunition ownership.
5. **Rest & Exhaustion Authority (`crates/df-rules/src/hero/vitals.rs`):**
   - `HeroVitals` tracks:
     - `concentrating_on: Option<String>`
     - `exhaustion: u8` (`0..=6`, SRD 5.2.1 p. 181): `-2 * level` penalty to all D20 Tests, `-5 * level` ft Speed penalty, death at level 6, reduced by 1 on a Long Rest.
     - `conditions: Vec<Condition>` (14 SRD 5.2.1 conditions).
     - `last_long_rest_game_secs: Option<u64>`: enforces 24-hour (`86_400` game-second) Long Rest cooldown (SRD 5.2.1 p. 185).

### 2.2 Economy & Inventory Strictness (`crates/df-table-host/src/world/inventory*`)

1. **Crafting Value Cap (SRD 5.2.1 p. 97):**
   - `GainSource::Made` rejects any batch whose total crafted output value exceeds `2x` the total copper value of consumed `made_from` materials (`InventoryError::CraftValueExceeded`). Crafting valued catalog goods from zero-value scavenged items is rejected.
2. **Uncatalogued Gathering Cap:**
   - `GainSource::Gathered` caps uncatalogued items at `<= 10` total held (`GATHERED_UNCATALOGUED_MAX = 10`) and marks them in `Inventory::non_sellable` so they cannot be priced (`operations::price`) or sold to shops (`InventoryError::NotSellable`).
3. **Carrying Capacity (`STR * 15 lb`, SRD 5.2.1 p. 178):**
   - `check_load` is enforced on `operations::move_between` (transfer route) and `inventory::change_own` (bag mutations, preserving starting-kit hand-out per SRD p. 15).
4. **Attunement Cap (SRD 5.2.1 p. 221):**
   - `Inventory::attuned` enforces a hard maximum of `3` attuned items (`MAX_ATTUNEMENT_SLOTS = 3`), rejects duplicate/unheld attunement, and automatically clears attunement if an item's count drops to `0`.

---

## Layer 3 — Grounded Check & Influence Judge (`crates/df-table-host/src/persona/check/*`)

1. **Injected Physical & Live Bounds (`df_rules::hero::HeroPhysicalBounds`):**
   - `judge_facts` injects computed SRD bounds:
     - `long_jump_ft = STR` (standing `STR / 2`) — SRD p. 185
     - `high_jump_ft = max(0, 3 + STR_mod)` (standing half) — SRD p. 183
     - `carry_lb = STR * 15`, `lift_lb = STR * 30` — SRD p. 178
     - `walk_speed_ft` (reduced by `5 * exhaustion`), `fly_speed_ft`
     - Live inventory IDs, known/prepared spells, remaining spell slots, and exhaustion level + d20 penalty.
2. **Closed-Schema `Feasibility` Classification:**
   - `Trivial | Uncertain | PhysicallyImpossible | SociallyUnwilling | SociallyHesitant`.
   - `PhysicallyImpossible` and `SociallyUnwilling` MUST set `check_required = false`; even a natural 20 cannot persuade an unwilling NPC or clear a 500-foot chasm.
3. **Direct `df_rules::influence::resolve` Integration (SRD 5.2.1 p. 184):**
   - `SociallyUnwilling` resolves via `Willingness::Unwilling` -> `InfluenceOutcome::NoRoll(NoRollCause::Unwilling)` (auto-fail, zero dice drawn).
   - `SociallyHesitant` resolves via `Willingness::Hesitant` -> `DC = max(15, target_intelligence)`, attitude Advantage/Disadvantage, and a 24-hour (`86_400` game-second) retry lockout tracked per `(character, target, topic)` on failure.
4. **Target, Feature & DM Override Locks:**
   - `target_creature` is locked to `scene_creatures` (scene-present IDs only) when provided; non-present targets are rejected with `CheckError::TargetNotInScene`.
   - `ModeGround::CharacterFeature` requires an explicit `feature_id` matching an entry in `CheckSheet::features`; missing or unknown IDs are rejected.
   - `dm_called` is strictly forbidden from overriding `ImpossibleNoCheck`, `PhysicallyImpossible`, or `SociallyUnwilling`.
   - Active `HeroVitals::exhaustion` applies `-2 * level` deterministically to resolved D20 totals.

---

## Layer 4 — Post-Narration Authority Verifier (`crates/df-table-host/src/persona/story_narrate.rs`)

1. **Closed-Schema `authority_violation` Judge:**
   - Runs alongside `names_in` and `reveals` inside `ask_narrator` (fail-closed on unreadable verdict; retries with `Retry::Authority` and fixed `AUTHORITY_REFUSAL` prompt feedback).
   - Rejects narration that claims any uncommitted mechanical mutation or contradicts server rulings:
     - `uncommitted_kill`
     - `uncommitted_spell`
     - `uncommitted_item_or_gold`
     - `uncommitted_teleport`
     - `ignored_failure_or_impossibility`
2. **`Moment::Stand` Server Verdict Requirement:**
   - Before narrating `Moment::Stand`, the server validates `validate_stand_verdict(&request.told)`, requiring either a non-empty server-produced `CommittedOutcome` (`told.outcome`) or an `Impossible` verdict (`told.impossible == true`). Unresolved deeds without a server verdict are rejected with `BadRequest`.

---

## Layer 5 — 3D Tactical Combat Authority Contract (`df-battle-host` / Lua ECS)

Layer 5 is implemented in the server-only Lua/ECS battle engine (`df-battle-host`, `assets/battle/rules/`) and upholds the same SRD 5.2.1 strictness invariants during 3D tactical combat:

- **Action Economy:** Strictly 1 Action, 1 Bonus Action, 1 Reaction per round, and finite Movement speed (reduced by `5 * exhaustion` ft and condition locks such as `Grappled` / `Restrained` / `Prone`).
- **Grid Geometry, Cover & Line of Sight:** Authoritative 3D/grid reach, ranged normal/long-range Disadvantage, Half (+2 AC) / Three-Quarters (+5 AC) / Total Cover blocking, and AoE template intersection computed server-side.
- **Resource & Vitals Parity:** Spell slots, Concentration saves (`DC = max(10, damage / 2)`), Conditions, Death Saving Throws, and Exhaustion synchronize bidirectionally with `df_rules::hero::HeroVitals` at battle entry and exit so tactical combat cannot duplicate resources or bypass tabletop cooldowns.
- **Thin Browser Client:** Browser clients only render server snapshots and emit typed action intents; zero combat rules run in client JS/WASM.

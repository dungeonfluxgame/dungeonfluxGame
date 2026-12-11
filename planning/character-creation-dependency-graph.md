# Character Creation Dependency & World-Consistency Graph (`ALPHA-077`)

Design specification for DungeonFlux's server-authoritative character creation dependency graph, mechanical `AutoFollow` propagation, and narrative-justified `ConsistencyAlert` (`JustifiedByStory`) exceptions.

All rules strictly follow **SRD 5.2.1 (CC-BY-4.0)**, remain **server-authoritative** in `df-table-host`, and evaluate consistency solely via **structured IDs, set membership, and saved snapshots** (zero keyword/word-list prose matching per `AGENTS.md`).

---

## 1. Complete Node Inventory

Every character creation facet represented across `HeroRecord` (`players/heroes.json`), `BuildDraft` (`players/creation.json`), `HeroSheet` (`df_rules::hero`), and `HeroState` (`players/hero-states.json`):

| # | `CreationNode` | Exact Slot ID(s) / Field(s) | Owner / Store | `BuildPart` | Notes |
|---|---|---|---|---|---|
| 1 | `HeroName` | `HeroRecord.name` | `book.rs` | Look Studio | Feeds sheet name + `IdentityFingerprint` |
| 2 | `Species` | `species` (`HeroRecord.species`) | `book.rs` + `BuildDraft` | Look Studio (`SlotFixed` in build) | 9 SRD 5.2.1 species (`dragonborn`, `dwarf`, `elf`, `gnome`, `goliath`, `halfling`, `human`, `orc`, `tiefling`) |
| 3 | `SpeciesAncestry` | `draconic-ancestry`, `elven-lineage`, `gnomish-lineage`, `giant-ancestry`, `fiendish-legacy` | `BuildDraft` | `Species` | Offered only for owning species (`df_rules::species::choice_groups`) |
| 4 | `SpeciesSize` | `species-size` (`small`/`medium`) | `BuildDraft` | `Species` | Choice for `human` & `tiefling`; derived fixed for other 7 species |
| 5 | `SpeciesSkill` | `keen-senses` (Elf), `human-skill` (Human) | `BuildDraft` | `Species` | Must not duplicate background/class/Skilled skills |
| 6 | `SpeciesSpellcasting` | `species-spellcasting` (`intelligence`/`wisdom`/`charisma`) | `BuildDraft` | `Species` | Elf, Gnome, Tiefling lineage casting ability |
| 7 | `HumanVersatile` | `versatile` + conditional `versatile-spell-list`, `versatile-cantrip-1..2`, `versatile-spell`, `versatile-casting-ability`, `skilled-1..3` | `BuildDraft` | `Species` | Human Origin feat (`alert`, `magic-initiate`, `savage-attacker`, `skilled`); non-repeatable feats collide with Background feat |
| 8 | `Class` | `class` (`HeroRecord.class`) | `book.rs` + `BuildDraft` | Look Studio (`SlotFixed` in build) | 12 SRD 5.2.1 classes |
| 9 | `ClassSkills` | `class-skill-1..4` (slice by `class.skill_count()`) | `BuildDraft` | `Skills` | Must not collide with Background/Species/Skilled skills |
| 10 | `ClassOrder` | `divine-order` (Cleric), `primal-order` (Druid) | `BuildDraft` | `Class` | Protector/Warden add armor+martial; Thaumaturge/Magician add +1 cantrip & WIS bonus to 2 INT skills |
| 11 | `FightingStyle` | `fighting-style` (Fighter) | `BuildDraft` | `Class` | `archery`, `defense`, `great-weapon-fighting`, `two-weapon-fighting` |
| 12 | `WarlockInvocation` | `invocation` + conditional `tome-cantrip-1..3`, `tome-ritual-1..2` | `BuildDraft` | `Class` | Pact of the Tome spells must be disjoint from class + Magic Initiate + species spells |
| 13 | `WeaponMastery` | `mastery-1..3` (slice by `class.mastery_count()`) | `BuildDraft` | `Class` | Barbarian/Paladin/Ranger/Rogue (2), Fighter (3); constrained by `class.may_master` |
| 14 | `RogueExpertise` | `expertise-1..2` (Rogue) | `BuildDraft` | `Class` | Options dynamically drawn from currently proficient skills (`granted_skills`) |
| 15 | `RogueLanguage` | `rogue-language` (Rogue) | `BuildDraft` | `Class` | Standard + Rare languages; disjoint from `language-1..2` (Thieves' Cant granted free) |
| 16 | `ClassTools` | `instrument-1..3` (Bard), `monk-tool` (Monk); fixed Druid/Rogue | `BuildDraft` | `Skills` | Feeds `tools_held` (excluded from `skilled-1..3` tools) and starting kit `(chosen tool)` |
| 17 | `ClassSpells` | `cantrip-1..4`, `spellbook-1..6` (Wizard), `prepared-1..4` | `BuildDraft` | `Class` | Wizard `prepared-1..4` is a strict subset of `spellbook-1..6`; Warlock disjoint from `tome-*` |
| 18 | `ClassEquipment` | `class-equipment` (`a`/`b`/`c`) | `BuildDraft` | `Equipment` | Sets armor, shield, weapons, gear, coins, AC, attacks, stealth disadvantage, heavy-armor STR check, ready-pose `gear_words` |
| 19 | `Background` | `background` | `BuildDraft` | `Background` | 4 SRD 5.2.1 backgrounds (`acolyte`, `criminal`, `sage`, `soldier`) |
| 20 | `BackgroundSubChoices` | `gaming-set` (Soldier), `background-cantrip-1..2`, `background-spell`, `background-casting-ability` (Acolyte/Sage Magic Initiate) | `BuildDraft` | `Background` | Dependent on `Background` feat & tool |
| 21 | `BackgroundEquipment` | `background-equipment` (`a`/`b`) | `BuildDraft` | `Equipment` | Kit A vs 50 GP; Kit A can include weapons (Daggers/Quarterstaff/Spear/Shortbow) & chosen gaming set |
| 22 | `AbilityMethod` | `ability-method` (`standard-array`/`point-buy`) | `BuildDraft` | `Abilities` | Controls valid score options & validation rule (array permutation vs 27pt budget) |
| 23 | `AbilityScores` | `strength`, `dexterity`, `constitution`, `intelligence`, `wisdom`, `charisma` | `BuildDraft` | `Abilities` | Base scores 8–15 |
| 24 | `AbilityIncrease` | `ability-increase` (`two-and-one`/`one-each`), `increase-two`, `increase-one` | `BuildDraft` | `Abilities` | Constrained to the 3 abilities of `Background`; `increase-two != increase-one` |
| 25 | `Languages` | `language-1`, `language-2` (+ free `Common`, `Druidic`, `Thieves' Cant`) | `BuildDraft` | `Languages` | Distinct picks from `STANDARD_LANGUAGES` (9 SRD languages) |
| 26 | `Alignment` | `alignment` (9 SRD alignments, labeled "Outlook" in UI) | `BuildDraft` | `Languages` | World/RP outlook |
| 27 | `Backstory` | `HeroRecord.backstory` (`quick`, `details`), `base_backstory`, `backstory_snapshot`, `story_exceptions` | `book.rs` | `Backstory` | Flavour-only; feeds `HeroStart.public_story` & live Storyteller (`turn_loop.rs`) |
| 28 | `LookPortrait` | `HeroRecord.portrait`, `look`, `pack`, `locked`, `look_snapshot` | `book.rs` + `look/` | Look Studio / Review Gallery | Visual representation; `PackItem::Ready` uses `vitals::hero_gear` |
| 29 | `DerivedSheetAndVitals` | `HeroSheet` (HP, AC, Init, Speed, Darkvision, Saves, Skills, Passive Perception, Attacks, Spell DC/Attack, Tools, Feats, Carry Capacity) + `HeroVitals` / `StartingKit` | Derived + `hero-states.json` | Review Stats / Sheet | Purely derived; `vitals::settle_vitals` & `kit_matches` re-sync on submit |

---

## 2. Directed Edge Table

### Part A: `AutoFollow` Edges (Hard Mechanical / Rule Propagation)

`graph::prepare_auto_follow` runs deterministically BEFORE `table.choose` + `table.fill` so legal upstream edits never fail with `PickRefused` due to stale downstream collisions, and emits `Vec<LinkedChange>` explaining every automatic follow-up.

| Edge ID | Upstream Node(s) | Downstream Node(s) | Propagation Rule (`AutoFollow`) |
|---|---|---|---|
| `af-species-groups` | `Species` | `SpeciesAncestry`, `SpeciesSize`, `SpeciesSkill`, `SpeciesSpellcasting`, `HumanVersatile` | Drop species-owned slots not in `choice_groups(new_species)`; auto-fill newly required species slots. |
| `af-species-ancestral-lang` | `Species` (initial build / `surprise` / species change) | `Languages` (`language-1`) | Seed `language-1` with SRD ancestral language (`dragonborn->draconic`, `dwarf->dwarvish`, `elf->elvish`, `gnome->gnomish`, `goliath->giant`, `halfling->halfling`, `orc->orc`) unless explicitly set in the same request. Swap out duplicate if `language-2` held it. (`human`/`tiefling` have no mandatory standard ancestral language.) |
| `af-species-traits` | `Species`, `SpeciesAncestry`, `SpeciesSize`, `AbilityScores` | `DerivedSheetAndVitals` | Recalculate Size, Speed, Darkvision, Resistances, Dwarven Toughness, Halfling Luck, Orc Relentless Endurance, Lineage spells, Breath Weapon DC. |
| `af-species-tome` | `Species`, `SpeciesAncestry` | `WarlockInvocation` (`tome-*`) | Clear any Book of Shadows pick granted by species/lineage, then refill. |
| `af-versatile-sub` | `HumanVersatile` | `versatile-*`, `skilled-*` | Drop previous Versatile feat/spell-list sub-slots; auto-fill newly required sub-slots. |
| `af-bg-sub` | `Background` | `BackgroundSubChoices`, `BackgroundEquipment` | Drop `gaming-set` or Magic Initiate slots when leaving Soldier / Acolyte / Sage; recompute kit contents/gold. |
| `af-bg-increases` | `Background`, `AbilityIncrease` | `increase-two`, `increase-one` | Clear `increase-two`/`increase-one` when `one-each` or no longer in `new_background.abilities`; auto-fill top ranked abilities. |
| `af-bg-skill-dedup` | `Background` | `ClassSkills`, `SpeciesSkill`, `HumanVersatile` (`skilled-*`) | Clear any skill pick colliding with `new_background.skills` (`acolyte: insight/religion`, `criminal: sleight-of-hand/stealth`, `sage: arcana/history`, `soldier: athletics/intimidation`), then auto-refill. |
| `af-bg-feat-dedup` | `Background` | `HumanVersatile` (`versatile`, `versatile-spell-list`) | If `versatile == new_background.feat` and non-repeatable (`alert`, `savage-attacker`), clear & refill. If both `magic-initiate` share spell list, switch `versatile-spell-list`. |
| `af-bg-tool-dedup` | `Background`, `BackgroundSubChoices`, `ClassTools` | `HumanVersatile` (`skilled-*`), Equipment | Clear colliding `skilled-*` tool picks and refill; update `(chosen tool)` in `StartingKit`. |
| `af-class-groups` | `Class` | All class-owned slots | Drop obsolete class slots, auto-fill new ones, grant free `Druidic` (Druid) / `Thieves' Cant` (Rogue). |
| `af-order-cantrips-training` | `ClassOrder` | `ClassSpells` (`cantrip-4`), `DerivedSheetAndVitals` | Toggle `cantrip-4`, Armor/Weapon Training, and WIS bonus to Arcana + Religion/Nature. |
| `af-invocation-tome` | `WarlockInvocation`, Spells | `tome-*` | Drop `tome-*` when leaving Pact of the Tome; refill any `tome-*` colliding with class/Magic Initiate spells. |
| `af-spellbook-prepared` | `spellbook-1..6` | `prepared-1..4` | Clear & refill any prepared spell removed from spellbook. |
| `af-skills-expertise` | Skills | `RogueExpertise` | Clear & refill any `expertise-*` whose skill is no longer proficient. |
| `af-lang-disjoint` | `Languages` | `RogueLanguage` | Keep `language-1..2` and `rogue-language` disjoint. |
| `af-ability-method` | `AbilityMethod` | `AbilityScores` | Switching `point-buy -> standard-array` with non-permutation scores normalizes cleanly to `class.suggested_array()`. |
| `af-abilities-derived` | `AbilityScores`, `AbilityIncrease`, Class/Species/Equipment/Style/Feats | `DerivedSheetAndVitals` | Recalculates modifiers, saves, skills, Passive Perception, HP, AC, Initiative, Heavy Armor Speed penalty (`-10 ft` if `STR < armor.strength_needed`), attacks, Spell DC/Attack, carry capacity, kit. |
| `af-submit-vitals-kit` | `DerivedSheetAndVitals` (on `Submit`) | `HeroState` (`vitals`, `kit`) | Re-syncs vitals and untouched starting kit on submit. |

---

### Part B: `ConsistencyAlert` Edges & Narrative-Justified Exceptions (`JustifiedByStory`)

**Core Invariant:** No `ConsistencyAlert` ever hard-blocks valid SRD 5.2.1 builds or `Submit`. Every alert offers:
- **Option A — 1-Tap Sync:** Auto-align the downstream facet to the world default.
- **Option B — Make It Part of Your Story (`JustifiedByStory`):** Inline custom backstory explanation field tied to that exact divergence's structured `edge_id` + `fingerprint`. Persisted on `HeroRecord`, fed into the Backstory Generator (`facts["story_exceptions"]`), and passed to the live Storyteller (`public_story_lines_with_hooks()`).

| Edge ID | Upstream | Downstream | Trigger Condition (IDs / Snapshots Only) | Option A: 1-Tap Sync | Option B: `JustifiedByStory` Custom Story Field |
|---|---|---|---|---|---|
| `ancestral-language` | `Species` (+ Tiefling Rogue `SpeciesAncestry`) | `Languages` / `RogueLanguage` | Species has SRD ancestral language `L` and `L` is not in `{language-1, language-2, rogue-language}`. | **Swap to `{L}`:** Sets `language-1 = L` (keeps `language-2`). | *"Explain why your {Species} doesn't speak {L} (and speaks {Chosen} instead):"* (e.g., *"Raised by mountain dwarves after being orphaned..."*) |
| `backstory-identity` | `HeroName`, `Species`, `SpeciesAncestry`, `Class`, `Background`, `Alignment`, `Languages` | `Backstory` | `!backstory.is_empty()` and `backstory_snapshot != current_identity_fingerprint`. Emits exact diff bullets. | **Update backstory to match:** Regenerates backstory with current build + active `story_exceptions`, updating snapshot. | *"Explain how your backstory bridges this change (or confirm it still fits):"* + **Save & mark consistent** / **Keep as-is**. |
| `portrait-visual` | `Species`, `SpeciesAncestry`, `SpeciesSize`, `Class`, Equipment | `LookPortrait` | `hero.locked` and `look_snapshot != current_visual_fingerprint`. | **Update look / ready stance:** Opens Look Studio or queues ready-stance pack refresh (never auto-spends without tap). | *"Explain why your look differs from your starting gear or size:"* or **Keep portrait as-is**. |
| `mastery-equipment` | Equipment | `WeaponMastery` | Any mastered weapon is not in current starting kit weapons. | **Match carried weapons:** Swaps uncarried mastery slot(s) to carried masterable weapons. | *"Explain why you mastered {Weapon} even though you don't carry one yet:"* |
| `casting-ability` | `AbilityScores`, `AbilityIncrease` | Lineage / Magic Initiate casting ability | Chosen casting ability modifier trails best of `{INT, WIS, CHA}` by `>= 2`. | **Switch to `{BestAbility}`** | *"Explain why your magic draws on {Chosen} instead of {Best}:"* or **Keep as-is**. |
| `background-outlook` *(StoryPrompt)* | `Background`, `Alignment` | `Backstory` | High-contrast RP pairings (`criminal` + `lawful-good`, `acolyte` + `chaotic-evil`). Purely optional `StoryPrompt`. | Opens `Backstory`. | *"A {Alignment} {Background} is a great hook — tell the Storyteller how that came to be:"* |

#### Staleness & Lifecycle Rule for `JustifiedByStory`
Each saved `StoryException` stores `edge_id` + `fingerprint` (e.g. `"elf|dwarvish,giant"`):
1. **Consistent again:** Alert disappears automatically.
2. **Matching divergence (`saved.fingerprint == current`):** Displays as `AlertResolution::JustifiedByStory { explanation }` (green `"Story-linked"` pill; editable/reopenable).
3. **Drifted divergence (`saved.fingerprint != current`):** Automatically re-opens as `AlertResolution::Unresolved { previous_explanation: Some(saved.explanation) }` pre-filled in the inline input so the player never loses text.

---

## 3. Target Module & Route Architecture

- **New pure graph module:** `crates/df-table-host/src/creation/graph.rs` (+ `graph_tests.rs`)
  - `ancestral_language`, `prepare_auto_follow`, `diff_linked_changes`, `evaluate_consistency`, `resolve_sync`, `active_story_hooks`, static `DEPENDENCY_LINKS`.
- **Persistence (`crates/df-table-host/src/seat/book.rs`):**
  - `IdentityFingerprint`, `VisualFingerprint`, `StoryExceptionKind`, `StoryException` on `HeroRecord` (`#[serde(default)]` for 100% legacy `heroes.json` compatibility) + `HeroRecord::public_story_lines_with_hooks()`.
- **Route (`crates/df-playground/src/path.rs` & `crates/df-table-host/src/creation/routes.rs`):**
  - `POST /play/creation/consistency` (`PLAY_CREATION_CONSISTENCY`) accepting `ConsistencyResolveAsk::{Sync, Explain, Acknowledge, Reopen}` and returning updated `CreationView`.
- **Wire additions (`crates/df-playground/src/pages/creation.rs`):**
  - `CreationView.{consistency_alerts, linked_changes, dependency_links}` (`#[serde(default, skip_serializing_if = "Vec::is_empty")]`).
- **Live Storyteller wiring (`desk.rs` + `narrative/turn_loop.rs`):**
  - Call `record.public_story_lines_with_hooks()` when building `HeroStart.public_story` and `PartyHeroSnapshot.backstory`.
- **Phone UI (`crates/df-playground/src/pages/build.rs` & `app/pages.rs`):**
  - Post-mutation `"Linked changes"` banner, per-row review marks (`To choose` / `Check consistency` / `Story hook` / `Story-linked`), inline `"Linked with"` navigation chips, inline Option A Sync + Option B `"Make it part of my story"` field/button per alert, and `"Story hooks woven into your hero"` summary on the Backstory screen.

---

## 4. Verification Matrix

- **Transitive `AutoFollow` cascades (9 tests):** ancestral language seeding across all 9 SRD species, background skill collision cascade, Human Versatile non-repeatable feat collision, Rogue skill -> Expertise cascade, Wizard spellbook -> prepared cascade, Cleric/Druid Order -> cantrip & training cascade, `point-buy -> standard-array` normalization, heavy-armor STR speed penalty, Warlock Tome disjointness.
- **Undo / determinism (3 tests):** reverting to consistent clears alert, unrelated explicit picks preserved, deterministic evaluation.
- **World-consistency & `JustifiedByStory` (9 tests):** Elf speaks Dwarvish Option A Sync & Option B Explain, stale explanation re-opening with prefill on further drift, backstory identity drift diff bullets + sync/explain/acknowledge, portrait visual drift (zero auto-spend), weapon mastery vs carried gear, end-to-end story hook propagation to `HeroStart` + `turn_loop` + `generate_backstory`, route custody & 500-char validation, legacy `heroes.json` backward compatibility.
- **Phone UI (`build_tests.rs`, 3 tests):** `BuildTap` action round-trip, review row marks & linked-changes banner, inline Option A/B controls & `"Linked with"` chips.

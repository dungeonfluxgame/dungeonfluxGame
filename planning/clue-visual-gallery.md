# Visual Evidence Gallery, Clue Dismissal & Consolidation (`ALPHA-125`, `ALPHA-126`, `ALPHA-135`)

> Implementation-ready architectural blueprint covering:
> - **`ALPHA-125`:** Storyteller-directed visual evidence generation (0, 1, or many images per clue), 100% `SessionSpendLedger`-metered & bounded async rendering, automatic HMAC-SHA256 `?ml=...` media signing, backward-compatible `live-state.json` persistence, and click-to-inspect multi-image galleries on Phone and TV.
> - **`ALPHA-126`:** Clue deletion / dismissal with immediate persistence and TV/phone broadcast, lightweight dismissed-clue anti-re-spam tracking, and zero-cost mobile confirmation + Undo ergonomics for long sessions.
> - **`ALPHA-135`:** Unlimited campaign clues (lifting the 8-lead eviction cap with bounded LLM prompt windowing) plus multi-select **Combine / Consolidate Clues** merging summaries, facts, and all attached `ALPHA-125` evidence photos with Undo.
>
> Fully aligned with `ALPHA-116` living upsertable clues ([character-portraits-and-cast-dossier.md](character-portraits-and-cast-dossier.md)) and `ALPHA-100` metered compute gating.

---

## 0. Hard Constraints & Architectural Alignment

1. **Full-stack Rust + WASM (`df-table-host`, `df-playground`):** Zero custom JavaScript or TypeScript application code; all lightbox state, thumbnail switching, zoom/swipe gestures, delete confirmation/undo banners, and TV reveal updates remain pure Rust + CSS.
2. **Zero Keyword/Word-List Matching for Gameplay Decisions:** Whether a clue receives `0`, `1`, or `2–3` evidence images — what visual angle(s), framing, and captions to generate, and whether a previously dismissed clue is reopened by a major new plot twist (`reopen_dismissed: bool`) — is decided strictly by the Storyteller via a closed JSON Schema (`strict: true`, `additionalProperties: false`), validated in Rust against enums, length limits, and canonical slugs.
3. **100% Metered & Gated (`ALPHA-100`):** Every clue image generation goes through `ImageGenerator::start` (`SessionSpendLedger::reserve_pool` + exact `SPEND` commit) plus a pre-flight low-pool safety floor check so low compute balance gracefully skips/defers clue imagery **without ever losing or delaying the text clue**.
4. **Automatic Signed Media Links (`?ml=...`):** Stored in the session media library (`assets/media/`) with plain filenames (`clue-<session_tag>-<clue_key>-<n>.png`). Wire fields use the existing `MEDIA_FIELDS` names (`picture` and `media`) so `crates/df-table-host/src/media_links.rs` signs every clue image automatically on `/play/frame`, `/tv/frame`, and `/play/..`.
5. **Single Clue Model (`ALPHA-116` Alignment):** `ClueRecord` extends the living upsertable clue design in [character-portraits-and-cast-dossier.md](character-portraits-and-cast-dossier.md) rather than introducing a parallel clue store. Unmet `PersonOfInterest` clues (e.g., Crone) never trigger NPC portraits; they only generate evidence imagery when the Storyteller emits a tangible physical artifact brief (wanted poster, witness sketch, wax seal).
6. **CSS Constraint:** Never add `prefers-reduced-motion` media queries to any stylesheet (`phone.css`, `theme.css`, `kit.css`).
7. **Compliance & Brand Hygiene:** Strictly PG-13 / Stripe AUP compliant (`content_safety_rule!()`), zero WotC Product Identity, zero `"Dungeon Master"` user-facing copy (`"Storyteller"`), zero hero proper names printed onto in-world signage.

---

## 1. Current State & Gaps

| Subsystem | Current File & Lines | Current Behavior | Gap for `ALPHA-125` + `ALPHA-126` |
| :--- | :--- | :--- | :--- |
| **Storyteller turn schema & prompt** | `crates/df-table-host/src/narrative/turn_loop.rs:71, 197–201, 298, 477, 546, 619–621, 1532` | Flat `story_lead_update: Option<String>` (`"Short Clue Title: what was found"`) and `story_leads: Vec<String>` (`MAXIMUM_STORY_LEADS = 8`). | Cannot upsert/deepen existing clues by stable `clue_key`, cannot request `0..=3` visual evidence images, no dismissed-clue awareness to prevent re-spamming deleted leads. |
| **Clue board sync & media validation** | `crates/df-table-host/src/narrative/turn_loop.rs:2265–2364, 3379–3381, 3845–3850`; `narrative.rs:910, 1029, 1055–1057`; `media_library.rs:147–150`; `playground.rs:488` | `clue_notes_from_leads` maps each flat string via `lead_stable_id` + `lead_headline_and_detail` and **hardcodes `picture: None` (`turn_loop.rs:2343`)**. `sync_clue_board` returns early when empty instead of clearing. `media_problem` & `needs_media_check` inspect only `note.picture`. | No clue image is ever generated; no background worker updates the board on image completion; deleting the last clue must emit `SceneChange::ClearClues {}` (since `ClueBoard::check` rejects empty `notes`); `media_problem` & `needs_media_check` must also validate `note.images[*].media`. |
| **Live-state persistence** | `crates/df-table-host/src/seat/live_state.rs:91, 154` | `LiveSessionCheckpoint` persists only `story_leads: Vec<String>`. | No structured `ClueRecord` persistence, no `Vec<ClueImage>` state (`Generating \| Ready \| Failed`), no `dismissed_clues` persistence, no crash-recovery reconciliation for in-flight images. |
| **Image generation & sizing** | `crates/df-table-host/src/imagegen/model.rs:85–139, 182–248`; `service.rs:411–563, 730–825`; `backend.rs:1202–1211` | `Purpose` has `Plate \| Background \| Portrait \| Figure`. `ImageGenerator::start` already enforces `SessionSpendLedger::reserve_pool` + exact `SPEND` commit (`max(flat, token)`). `openai_size` supports `1024x1024`, `1536x1024`, `1024x1536`. `shape_kept` warns on `>3%` aspect drift. | No `Purpose::Evidence` or `Aspect::SQUARE` (`1:1`, exact `1024x1024` native on OpenAI `gpt-image-1` and `1024x1024` on `fal-schnell`) and no tabletop prop/evidence photography direction template. |
| **Signed media links** | `crates/df-table-host/src/media_links.rs:87, 239–373`; `crates/df-playground/src/path.rs:229, 352–356` | `MEDIA_FIELDS = ["picture", "plate", "portrait", "sheet", "media", "art"]`. Streaming extractor recursively signs any plain filename under those keys on `/play/frame`, `/tv/frame`, `/play/..`. `media_file(name)` appends `?ml=<sig>`. | Ready to reuse **as-is** (`0` changes to `MEDIA_FIELDS`) as long as `ClueImage` stores its filename in field **`media: Option<String>`** and `ClueNote` mirrors the cover image in **`picture: Option<String>`**. |
| **Shared wire model & seat actions** | `crates/df-playground/src/clues.rs:18–34, 90–138`; `seat/wire.rs:1115–1117`; `df-table-host/src/seat/routes.rs:2038–2043, 2192–2230` | `ClueNote` (`#[serde(deny_unknown_fields)]`) has only `picture: Option<String>`. `SeatAction` only has `ShowClue { said, clue }` and `CloseClue { said }`. | Cannot carry `1..N` images, per-image captions, or `Generating \| Ready \| Failed` status. No `DeleteClue` / `RestoreClue` action (or `DELETE /play/seat/clues/{clue_id}` route) to dismiss stale clues. |
| **Phone Clues tab & lightbox** | `crates/df-playground/src/pages/screens.rs:377–385, 532–548, 1650–1778`; `app/pages.rs:161–167, 278–299, 367–457, 855–870`; `view/look.rs:39–101`; `app/look.rs:503–545`; `assets/playground/phone.css:427–444, 1059–1068` | Phone Clues tab renders `PickCard`s from `table_clues()`. Tapping a card opens `.ph-clue-viewer` (reusing `LookViewer` with double-tap zoom + horizontal swipe + `"Show on the table"`). | 1) No photo-count/developing badge on clue cards.<br>2) `ClueViewer` prev/next steps across *clues*, not *images of the opened clue*.<br>3) No thumbnail switcher strip or per-image caption.<br>4) Empty/generating `picture` leaves `<figure class="ph-viewer-frame">` blank instead of a graceful developing placeholder or text-dossier card.<br>5) No delete/dismiss button, confirmation flow, or Undo banner. |
| **TV Clue Board & Full-Screen Clue** | `crates/df-playground/src/kit/draw/clue_board.rs:16–95`; `view/clues.rs:84–172`; `assets/playground/theme.css:2993–3009` | TV Clue Board renders `.kit-note` tiles with single `note.picture`, auto-opening for `CLUE_BOARD_OPEN_MS` on `board_identity()` change. `SeatAction::ShowClue` projects a single `note.picture` in `.tv-shown-clue`. | No multi-image count pill on TV board tiles; `ShowClue` cannot select a specific image (`image_id`); `.tv-shown-clue` shows no per-image caption or `Evidence 2 of 3` indicator; TV has no optional click-to-inspect cycle for desktop/touch displays. |

---

## 2. Data Model & Persistence

### 2.1 Shared Wire Types (`crates/df-playground/src/clues.rs`)

Add `ClueImageStatus` and `ClueImage`, and extend `ClueNote` with backward-compatible `#[serde(default)]` fields so all existing JSON fixtures (`assets/playground/fixtures/*.json`) and static story clues (`persona/story_clues.rs`) remain 100% valid:

```rust
/// Lifecycle state of one generated visual evidence photograph attached to a clue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClueImageStatus {
    /// Queued or actively rendering on the server image backend.
    Generating,
    /// Stored in `assets/media/` and ready to display via signed `?ml=...` URL.
    #[default]
    Ready,
    /// Generation failed, timed out, or was moderated; text clue remains intact.
    Failed,
}

/// One generated (or in-flight) visual evidence photograph attached to a [`ClueNote`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClueImage {
    /// Stable image id within the clue (e.g. `ledger_front` or `img-1`).
    pub id: String,
    /// Plain media filename (`clue-<tag>-<clue_key>-<n>.png`) once `status == Ready`.
    /// Field is intentionally named `media` so `df_table_host::media_links::MEDIA_FIELDS`
    /// automatically HMAC-SHA256 signs it on every phone and TV frame response.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<String>,
    /// Concise player-facing caption describing this specific evidence angle/view.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub caption: String,
    /// Current rendering status (`generating`, `ready`, `failed`).
    #[serde(default)]
    pub status: ClueImageStatus,
    /// Turn number when this evidence image was discovered/requested.
    #[serde(default)]
    pub created_turn: u64,
}
```

Extend `ClueNote` (`crates/df-playground/src/clues.rs:20–34`):

```rust
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClueNote {
    /// Stable per-clue id (`clue_id` / `clue_key`), used across upserts, TV projection, and
    /// deletion/dismissal (`ALPHA-126`).
    pub id: String,
    pub name: String,
    pub detail: String,
    #[serde(default)]
    pub worked_out: bool,
    /// Primary cover picture from the media library (first `Ready` entry in `images`, or
    /// legacy single-image fixture picture). Kept for zero-breakage compatibility.
    #[serde(default)]
    pub picture: Option<String>,
    /// Zero, one, or many visual evidence images attached to this clue (oldest first).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<ClueImage>,
    /// True when the clue's summary or imagery was refreshed on the current/previous turn
    /// (`ALPHA-116` freshness cue).
    #[serde(default, skip_serializing_if = "is_false")]
    pub updated: bool,
}
```

Helper methods on `ClueNote`:
- `pub fn primary_picture(&self) -> Option<&str>`: returns the first `images` entry where `status == Ready` and `media.is_some()`, falling back to `self.picture.as_deref()`.
- `pub fn display_images(&self) -> Vec<ClueImage>`: returns `self.images` when non-empty; otherwise, if legacy `self.picture` is `Some(p)`, synthesizes a single `Ready` `ClueImage { id: "cover", media: Some(p), caption: String::new(), status: Ready, created_turn: 0 }`. This unifies static story fixtures (`persona/story_clues.rs`) and dynamically generated multi-image clues in one UI path.
- `pub fn ready_image_count(&self) -> usize` and `pub fn generating_image_count(&self) -> usize`.

**Board identity & validation (`df-playground/src/clues.rs:90–138`):**
- `ClueBoard::board_identity(&self)` MUST hash every `ClueImage` (`id`, `media`, `caption`, `status`, `created_turn`) and `note.updated` so any `Generating -> Ready` transition, newly appended 2nd/3rd photo, or clue deletion produces a new board hash and triggers redraws on both TV and phones.
- `ClueBoard::check(&self)` validates:
  - `note.images.len() <= MAXIMUM_CLUE_IMAGES` (`crates/df-playground/src/limits.rs`: generous wire cap `16`, while server generation enforces `DEFAULT_MAX_IMAGES_PER_CLUE = 3`).
  - Each `ClueImage::id` passes `checks::labelled("a clue image's id", &img.id)?` and is unique within `note.images`.
  - If `img.media` is `Some(ref media)`, passes `checks::labelled("a media name", media)?`.
  - `img.caption.chars().count() <= MAXIMUM_CAPTION_CHARACTERS`.
- **Important (`media_library.rs:147–150` & `playground.rs:488`):** Update `media_problem` and `needs_media_check` for `SceneChange::Clues { notes }` to iterate over both `note.picture.as_deref()` AND `note.images.iter().filter_map(|img| img.media.as_deref())`, so every `Ready` clue image is validated against `assets/media/` before reaching clients.

**Optional image selection on TV full-screen projection (`TvScene` & `SeatAction`):**
- `TvScene` (`df-playground/src/fixture.rs:649`): add `#[serde(default, skip_serializing_if = "Option::is_none")] pub shown_clue_image: Option<String>` alongside existing `pub shown_clue: Option<String>`.
- `SceneOverlay` (`df-playground/src/scene.rs:193`): add `pub shown_clue_image: Edit<String>`.
- `SceneChange::ShowClue` (`df-playground/src/scene.rs:322`) and `SeatAction::ShowClue` (`df-playground/src/seat/wire.rs:1115`): add `#[serde(default, skip_serializing_if = "Option::is_none")] pub image_id: Option<String>`.
- `shown_clue_differs` (`df-playground/src/overlay/changes.rs:104`): compare `before.shown_clue_image != after.shown_clue_image` as well as `before.shown_clue` and `note(before) != note(after)`.
- When `image_id` is `None` (or no longer present), TV renders `note.primary_picture()`.

### 2.2 Canonical Server-Side Clue Store, Dismissal Tracking & `live-state.json` Persistence

Align directly with `ALPHA-116` (`planning/character-portraits-and-cast-dossier.md` §3) in a new module `crates/df-table-host/src/narrative/clues.rs`:

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ClueKind {
    #[default]
    Evidence,
    Lead,
    PersonOfInterest,
    LocationHook,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum EvidenceFraming {
    #[default]
    MacroCloseup,
    TabletopFlatlay,
    DocumentPage,
    SketchHandout,
    SceneDetail,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct ClueImageRecord {
    pub(crate) id: String,            // e.g. "ledger_front" (sanitized view_key)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) media: Option<String>, // "clue-<tag>-<clue_key>-1.png" once Ready
    pub(crate) caption: String,
    pub(crate) framing: EvidenceFraming,
    /// Stored for provenance / diagnostics; never sent to clients.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(crate) visual_prompt: String,
    pub(crate) status: df_playground::clues::ClueImageStatus,
    pub(crate) created_turn: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct KnownFact {
    pub(crate) turn: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(crate) place_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) source_speaker: Option<String>,
    pub(crate) text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct ClueRecord {
    pub(crate) id: String,            // canonical stable clue_id / clue_key
    pub(crate) kind: ClueKind,
    pub(crate) title: String,
    pub(crate) summary: String,       // living upserted synthesis
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) facts: Vec<KnownFact>, // capped chronological provenance (ALPHA-116)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) linked_person_id: Option<String>, // ALPHA-116 People Dossier cross-link
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) images: Vec<ClueImageRecord>,
    pub(crate) worked_out: bool,
    pub(crate) first_turn: u64,
    pub(crate) updated_turn: u64,
}

/// Lightweight dismissed-clue tombstone persisted across turns and restarts (`ALPHA-126`).
/// Prevents the Storyteller from re-spamming deleted clues verbatim and enables instant $0 Undo.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct DismissedClue {
    pub(crate) id: String,
    pub(crate) title: String,
    /// Bounded snapshot of the removed clue (with already-generated media filenames) so
    /// `RestoreClue` / Undo restores it instantly without re-spending image credits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) snapshot: Option<ClueRecord>,
    pub(crate) dismissed_turn: u64,
    pub(crate) dismissed_by_seat: u64,
}
```

### 2.3 Backward-Compatible `live-state.json` Migration

In `crates/df-table-host/src/seat/live_state.rs:68–94`:

```rust
#[serde(default, skip_serializing_if = "Vec::is_empty")]
pub(crate) story_leads: Vec<String>,          // Legacy field kept for zero-breakage deserialization
#[serde(default, skip_serializing_if = "Vec::is_empty")]
pub(crate) clues: Vec<ClueRecord>,            // Canonical ALPHA-116 + ALPHA-125 clue records
#[serde(default, skip_serializing_if = "Vec::is_empty")]
pub(crate) dismissed_clues: Vec<DismissedClue>, // ALPHA-126 dismissed tombstones (capped at 32)
#[serde(default)]
pub(crate) clue_images_generated: u32,        // Persisted session image cap counter
```

**Migration & restart reconciliation (`LiveSessionCheckpoint::resolved_clues(&self, media_dir: &Path) -> Vec<ClueRecord>`):**
1. **Legacy upgrade:** If `self.clues.is_empty()` and `!self.story_leads.is_empty()`, convert each legacy string deterministically using existing `lead_stable_id` and `lead_headline_and_detail` (`turn_loop.rs:2283–2320`) into a `ClueRecord` with `kind: ClueKind::Lead`, `images: Vec::new()`, `first_turn: 0`, `updated_turn: self.turn_number` (skipping any `id` already present in `self.dismissed_clues`).
2. **In-flight crash recovery:** For every `ClueImageRecord` with `status == ClueImageStatus::Generating`:
   - If `media` is `Some(file)` and `media_dir.join(file).is_file()`, promote to `Ready`.
   - Otherwise, mark `status = ClueImageStatus::Failed` (never leave an orphaned spinner after a container restart; the text clue stays intact).
3. **Missing-file guard:** For any `Ready` image whose `media` file was pruned from disk, downgrade to `Failed` and clear `media: None` so clients never request a `404` image.
4. **Checkpointing:** `save_checkpoint` writes `checkpoint.clues`, `checkpoint.dismissed_clues`, and `checkpoint.clue_images_generated`, and leaves legacy `checkpoint.story_leads` empty once upgraded.

---

## 3. Closed Storyteller Schema & Prompt Engineering

### 3.1 Turn Context Fed to the Storyteller (`build_turn_facts`)

In `crates/df-table-host/src/narrative/turn_loop.rs:1525–1534`, replace `"active_leads": state.story_leads` with compact `"active_clues"` and `"dismissed_clues"`:

```json
"active_clues": [
  {
    "clue_key": "clue_harbour_ledger",
    "kind": "evidence",
    "title": "Harbour Master's Ledger",
    "summary": "Page 14 shows midnight cargo scraped out and re-inked in a fresher hand.",
    "worked_out": false,
    "image_views": ["ledger_open_spread", "wax_seal_closeup"]
  }
],
"dismissed_clues": [
  {
    "clue_key": "clue_tavern_rumour",
    "title": "Drunken Dockhand Rumour"
  }
]
```

- Feeding `image_views` lets the Storyteller know **which visual angles already exist** so deepening a clue on a later turn appends only new angles (`"back_cover_cipher"`) without regenerating `"ledger_open_spread"`.
- Feeding `dismissed_clues` (capped to the most recent `32` keys/titles) ensures the Storyteller knows which leads the players deliberately cleared so it does not re-spam them on subsequent turns.

### 3.2 Closed JSON Schema (`storyteller_turn_schema`)

Replace flat `story_lead_update` with `clue_updates` (strict JSON Schema, `additionalProperties: false`, zero keyword matching in Rust):

```json
"clue_updates": {
  "type": "array",
  "items": {
    "type": "object",
    "additionalProperties": false,
    "required": [
      "clue_key",
      "kind",
      "title",
      "summary",
      "worked_out",
      "reopen_dismissed",
      "visual_evidence"
    ],
    "properties": {
      "clue_key": { "type": "string" },
      "kind": {
        "type": "string",
        "enum": ["evidence", "lead", "person_of_interest", "location_hook"]
      },
      "title": { "type": "string" },
      "summary": { "type": "string" },
      "worked_out": { "type": "boolean" },
      "reopen_dismissed": { "type": "boolean" },
      "visual_evidence": {
        "type": "array",
        "items": {
          "type": "object",
          "additionalProperties": false,
          "required": ["view_key", "caption", "framing", "visual_prompt"],
          "properties": {
            "view_key": { "type": "string" },
            "caption": { "type": "string" },
            "framing": {
              "type": "string",
              "enum": [
                "macro_closeup",
                "tabletop_flatlay",
                "document_page",
                "sketch_handout",
                "scene_detail"
              ]
            },
            "visual_prompt": { "type": "string" }
          }
        }
      }
    }
  }
}
```

**Rust validation, upsert & anti-re-spam gating (zero heuristics/word matching):**
- Accept at most `MAXIMUM_CLUE_UPDATES_PER_TURN = 2` updates per turn (truncate excess deterministically).
- Sanitize `clue_key` and `view_key` via existing ASCII slug rules (`[a-z0-9_-]`, max 32 chars, fallback to hash if blank after trim); reject empty `title` or `summary`.
- **Dismissed-clue anti-re-spam gate (`ALPHA-126`):**
  - If `clue_key` exists in `dismissed_clues`:
    - When `update.reopen_dismissed == false`: **suppress silently** (log `NARRATIVE clue_update_suppressed clue=<key> reason=dismissed`), preventing stale leads from re-appearing after players deleted them.
    - When `update.reopen_dismissed == true`: remove `clue_key` from `dismissed_clues` and re-insert/update the clue cleanly with the genuinely new development (inheriting any previously generated `Ready` images from the tombstone snapshot if still on disk, so reopening never re-pays for old views).
- Upsert into `state.clues` by `clue_key`:
  - Existing key -> overwrite `title`, `summary`, `worked_out`, bump `updated_turn`, append `KnownFact` provenance (capped at `8`), preserve existing `images` and `linked_person_id`.
  - New key -> insert new `ClueRecord` without silently evicting earlier clues (see §7 `ALPHA-135`: unlimited campaign storage with bounded Storyteller prompt windowing).
- For `visual_evidence`:
  - Deduplicate by `view_key` against existing `clue.images` (case-insensitive) and within the same turn's array.
  - Cap total images on one clue at `MAX_IMAGES_PER_CLUE = 3` (`3 - clue.images.len()` remaining slots).
  - Cap new renders admitted in one turn across all clues at `MAX_CLUE_IMAGES_PER_TURN = 3`.
  - **Crone / `ALPHA-116` boundary enforcement:** For `kind == PersonOfInterest` with `linked_person_id.is_none()`, the Storyteller prompt instructs `visual_evidence: []` unless the party physically inspects a tangible artifact (e.g., `framing: "document_page"` or `"sketch_handout"` for a posted bounty notice or witness sketch). Never generate a face portrait of an unmet NPC.

### 3.3 Storyteller Prompt Guidance (Added to `STORYTELLER_TURN_INSTRUCTION`)

Add concise closed-schema guidance to `STORYTELLER_TURN_INSTRUCTION` (`turn_loop.rs:197–201`):
- Emit `clue_updates: []` on ordinary conversational turns with no new or deepened clues.
- When the party discovers or deepens a clue, reuse its exact `clue_key` from `adventure.active_clues` to update `summary` (never create duplicate cards for the same clue).
- Never re-emit a `clue_key` listed in `adventure.dismissed_clues` (keep `reopen_dismissed: false`) unless a genuinely major new in-world twist or physical discovery reopens that lead (then set `reopen_dismissed: true`).
- Populate `visual_evidence` (`0..=3` items) whenever a clue has inspectable physical evidence:
  - **0 images:** Purely verbal rumor, overheard whisper, or unmet `person_of_interest` with no physical artifact.
  - **1 image:** Single clear physical item (a tarnished signet ring, a torn coat-of-arms scrap, a cracked vial, a muddy boot print).
  - **2–3 images:** Multi-faceted evidence the party inspects from several angles or discovers in layers across turns (e.g., open ledger spread + close-up of scraped ink & broken wax seal; front of a folded map + reverse cipher notes; wanted notice + suspect charcoal sketch).
- Never repeat an existing `view_key` already listed in `active_clues[*].image_views`.
- Write each `visual_prompt` as a concrete physical prop description (materials, wear, stains, markings, practical candlelight/daylight, resting surface) — strictly PG-13, no modern objects, no hero proper names on signs/labels, no WotC IP.

### 3.4 Photorealistic Tabletop Prop / Evidence Photography Prompt Template

Add **`Purpose::Evidence`** to `crates/df-table-host/src/imagegen/model.rs:85–139`:
- `Purpose::Evidence.key()` -> `"evidence"`
- `Purpose::Evidence.default_aspect()` -> `Aspect::SQUARE` (`1:1`, adding `pub const SQUARE: Self = Self { width: 1, height: 1 };` to `Aspect` at `model.rs:182`)
  - **Why `1:1` square (`1024x1024`)?** `openai_size` (`backend.rs:1203–1211`) maps `w == h` to exact `"1024x1024"` (`0%` aspect drift under `shape_kept`, lowest OpenAI token cost, `$0.04` flat supplier / `$0.006` on `fal-schnell`) and frames cleanly across square TV board tiles, 4:3 phone cards, thumbnail strips, and full-screen zoom lightboxes. (An explicit `3:2` override remains available if needed for wide maps, since `1536x1024` is also native on OpenAI.)
- `Purpose::Evidence.direction()`:
  ```rust
  Self::Evidence => concat!(
      "Intended use: a close-up tabletop prop and physical evidence photograph for a ",
      "tabletop role-playing game, centred cleanly for inspection on phone and television."
  ),
  ```

Dedicated prompt assembler in `crates/df-table-host/src/narrative/clue_images.rs` (`build_clue_evidence_prompt`), matching DungeonFlux's live-action 35mm house style (`HOUSE_PHOTOREALISM_CLOSING` in `scene_plate.rs:72–77`):

```text
Live-action 35mm forensic prop photograph of physical medieval-fantasy evidence: <visual_prompt>.
Framing: <framing_direction>.
Context: Found at <location>; warm practical candlelight or overcast natural window light on weathered wood, stone, or rough linen.
Text & detail discipline: favor authentic physical wear, wax sigils, ink smudges, torn fibers, and period handwriting over blocks of modern readable text; never print player hero names on labels or signage.
Unretouched live-action period drama film insert shot on real 35mm film; fine organic grain, crisp tactile textures, matte aged parchment/metal/wood, natural shallow depth of field. Strictly NOT a painting, illustration, concept art, digital art, anime, or 3D CGI render. Strictly PG-13 with no gore or explicit content.
```

Where `<framing_direction>` maps deterministically from `EvidenceFraming`:
- `MacroCloseup`: `"Extreme macro close-up (85mm lens, f/2.8), filling the frame with the object's fine engraved marks, wax impressions, or material flaw."`
- `TabletopFlatlay`: `"Overhead 90-degree tabletop flat-lay (50mm lens), physical evidence laid neatly on dark weathered timber with natural directional side-light."`
- `DocumentPage`: `"Tight angled photograph of a physical parchment page, ledger, or notice resting flat on a dark table, creased edges and authentic iron-gall ink smudges."`
- `SketchHandout`: `"Photograph of a physical hand-drawn charcoal and sepia-ink field sketch on rough rag paper resting on a worn wooden tavern table (real paper grain photographed on 35mm film, not digital art)."`
- `SceneDetail`: `"Cinematic 35mm detail insert shot (50mm lens) showing the physical clue in situ at the discovery spot, shallow depth of field isolating the evidence."`

---

## 4. Async Non-Blocking Rendering, Metering, Cost Guardrails & Clue Deletion Routes

### 4.1 Owned `ClueStore` & `ClueImageQueue` Lifecycle

Add `ClueStore` (wrapping `Mutex<ClueBookState>` with `clues: Vec<ClueRecord>`, `dismissed_clues: Vec<DismissedClue>`, and `images_generated: u32`) and `ClueImageQueue` in `crates/df-table-host/src/narrative/clue_images.rs`, owned by `NarrativeDirector` / `DmSessionHandle` (`turn_loop.rs:250–283`):
- Bounded Tokio `mpsc::channel(MAX_QUEUED_CLUE_IMAGES)` (`16`) drained by **1** background worker task per session (`JoinHandle<()>`).
- Aborted immediately in `DmSessionHandle::stop()` and `Drop` (identical ownership discipline to `PlateSlot`).
- Runs at `Priority::Normal` with concurrency `1`, so live TV scene plates and interactive turns are never starved or delayed (`0ms` turn-loop blocking).
- Shared `Arc<ClueStore>` is never locked across `.await`. Both the turn loop, the `ClueImageQueue` worker, and `seat/routes.rs` (for `DeleteClue` / `RestoreClue`) mutate the single authoritative clue state cleanly.
- If a clue is deleted while one of its images is still queued, the worker checks `store.has_active_clue(&job.clue_id)` before calling `ImageGenerator::start` and skips the job (`$0` spent). If an image was already in flight at the provider when deleted, the completed filename is stored on the `DismissedClue::snapshot` (if still present) rather than re-appearing on the active board!

### 4.2 End-to-End Flow & `SessionSpendLedger` Gating (`ALPHA-100`)

```mermaid
flowchart TD
    A["Storyteller emits clue_updates[]"] --> B["Rust validates, checks dismissed_clues,\nupserts ClueRecord (dedupe clue_key + view_key)"]
    B --> C{"visual_evidence non-empty\n& imagegen generates()?"}
    C -- No --> D["Publish text ClueBoard + checkpoint (<5ms)"]
    C -- Yes --> E["Check caps:\n<=3/clue, <=3/turn, <=12/session"]
    E --> F["Pre-flight SessionSpendLedger check:\ncheck_pool(est) & balance - est >= floor ($0.25)"]
    F -- Low pool / over cap --> G["Skip image gracefully (text clue intact!)\nLog NARRATIVE clue_image_skipped"]
    F -- Admitted --> H["Append ClueImage(status=Generating)\nPublish ClueBoard + save live-state.json"]
    H --> I["Enqueue job in ClueImageQueue (1 worker)"]
    I --> J["Verify clue still active -> ImageGenerator::start(Purpose::Evidence, 1:1)\nAtomic reserve_pool -> Provider -> SPEND commit\nStore clue-<tag>-<key>-<n>.png in assets/media/"]
    J -- Stored --> K["Update ClueImage(status=Ready, media=file)\nSave live-state.json -> sync_clue_board()"]
    J -- Failed / Refused --> L["Update ClueImage(status=Failed)\nRelease reservation -> sync_clue_board()"]
    K --> M["Next /play/frame & /tv/frame auto-signs ?ml=...\nPhone grid, open lightbox & TV reveal update live"]
```

### 4.3 Exact Metering, Limits & Cost Guardrails

| Guardrail | Constant / Env Var | Default | Purpose |
| :--- | :--- | :--- | :--- |
| Max active clues | Uncapped in `live-state.json` (wire safety ceiling `MAXIMUM_CLUE_NOTES = 1_000`) | Unlimited (`ALPHA-135`) | Never silently evicts campaign clues; TV renders compact top strip & Storyteller receives a bounded working window (see §7). |
| Max dismissed tombstones | `MAXIMUM_DISMISSED_CLUES` | `32` | Bounds `live-state.json` & Storyteller prompt size (FIFO eviction). |
| Max images per clue | `DEFAULT_MAX_IMAGES_PER_CLUE` / `DF_CLUE_IMAGES_PER_CLUE` | `3` | Supports 1..3 rich views per clue (e.g., overview + close-up + reverse) without unbounded growth. |
| Max new clue images per turn | `DEFAULT_MAX_CLUE_IMAGES_PER_TURN` | `3` | Prevents a single turn from queuing a massive backlog. |
| Max clue images per session | `DEFAULT_CLUE_IMAGE_SESSION_CAP` / `DF_CLUE_IMAGE_SESSION_CAP` | `12` | Hard session COGS ceiling (persisted in `live-state.json`). |
| Low-pool safety floor | `DEFAULT_CLUE_IMAGE_POOL_FLOOR_MICRO_USD` / `DF_CLUE_IMAGE_POOL_FLOOR_MICRO_USD` | `250_000` (`$0.25`) | Reserves remaining credit for Storyteller text/TTS/rolls when pool is enforced (`app.spend().enforced()`); skips optional clue photos cleanly instead of draining the table mid-turn. |
| Per-image timeout | `CLUE_IMAGE_TIMEOUT` | `120s` | Bounds waiter task; `ImageGenerator::start` owns backend deadline & `SPEND` settlement. |
| Filename format | `clue-<session_tag>-<clue_key>-<ordinal>.png` | ASCII plain name | Guaranteed unique across sessions/restarts, passes `plain_name` (`<= 239` chars) and `is_plain_file_name`. |

**Measured Supplier Cost Impact (`df_commerce::margin::image_supplier_micro_usd`, `1024x1024`):**
- `openai` (`gpt-image-1`, `1024x1024`): `40_000` micro-USD (`$0.04`/image) -> max `$0.48` supplier across a full 12-image session.
- `fal-schnell` (`1024x1024` -> `2 MP` ceil per `margin.rs:254–256`): `6_000` micro-USD (`$0.006`/image) -> max `$0.072` supplier across 12 images.
- `bfl` (`1024x1024`): `80_000` micro-USD (`$0.08`/image) -> max `$0.96` supplier across 12 images.
- Every succeeded generation commits `max(flat_supplier, token_supplier)` via `ImageGenerator::make_and_store` (`imagegen/service.rs:774–799`) and emits the standard `SPEND` audit line.
- Every pre-flight skip or `InsufficientPool` refusal emits `NARRATIVE clue_image_skipped clue=<key> view=<view> reason=<low_pool|session_cap|clue_cap|disabled|dismissed>` and preserves the text clue untouched.

### 4.4 Signed Media URL Delivery

No changes are required to `crates/df-table-host/src/media_links.rs`:
1. `sync_clue_board` applies `SceneChange::Clues { notes }` (or `SceneChange::ClearClues {}` when `notes.is_empty()`).
2. When a phone polls `/play/frame` or TV polls `/tv/frame`, `media_links::sign_answers` runs `extract_media_names` over the JSON body.
3. Because `ClueNote::picture` matches `"picture"` and every `ClueImage::media` matches `"media"` (both in `MEDIA_FIELDS` at `media_links.rs:87`), the server automatically signs every ready clue image into the `X-DF-Media-Links` response header.
4. On the WASM client, `photo()` (`df-playground/src/view/kit.rs:57`) and `art()` (`df-playground/src/phone_kit/draw/page.rs`) call `path::media_file(name)` (`path.rs:352`), which appends `?ml=<expires>.<hmac>` transparently.

### 4.5 Clue Deletion & Undo Server Surface (`ALPHA-126`)

Preserve DungeonFlux's single-action-route architecture (`df-playground/src/path.rs:71–75`: all live seat actions flow through authenticated `POST /play/seat/action`) while also exposing a thin REST alias if external/host tooling calls directly:

1. **Primary Phone Action (`POST /play/seat/action` -> `SeatAction`, `crates/df-playground/src/seat/wire.rs:1115–1117`):**
   - `SeatAction::DeleteClue { said: u64, clue: String }` -> `SeatOutcome::ClueDeleted { clue: String }`
   - `SeatAction::RestoreClue { said: u64, clue: String }` -> `SeatOutcome::ClueRestored { clue: String }`
2. **Optional Thin REST Route (`crates/df-table-host/src/seat/routes.rs`):**
   - `DELETE /play/seat/clues/{clue_id}` (authenticated via `SeatCaller::of(state, headers)`), delegating directly to the same `delete_clue(state, seat, clue_id)` handler — zero parallel logic.
3. **Authorization & Atomicity (`delete_clue` / `restore_clue`):**
   - Any seated player (or host seat) in active play may dismiss or undo a clue, matching `ShowClue` / `CloseClue` (`seat/routes.rs:2204–2230`).
   - `delete_clue(state, seat, clue_id)`:
     1. Calls `state.narrative().delete_clue(&clue_id, seat)`: removes `ClueRecord` by exact `id`, pushes `DismissedClue` (with `snapshot: Some(record)`) capped at `32`. If not found on the live store (or board), returns `SeatError::UnknownClue { clue }`.
     2. Atomically updates and persists `live-state.json` (`save_checkpoint`).
     3. Synchronizes the shared playground scene immediately:
        - If remaining `notes` is non-empty -> `SceneChange::Clues { notes }`.
        - If remaining `notes` is empty -> **`SceneChange::ClearClues {}`** (prevents `SceneError::Empty("the clue board")` from `ClueBoard::check()`).
        - If `fixture.tv.shown_clue.as_deref() == Some(clue_id)` -> append **`SceneChange::ClearShownClue {}`** in the same `apply_scene_changes` batch so the deleted clue vanishes from the TV immediately.
     4. Emits audit line: `SEAT clue deleted seat=<seat> clue=<clue_id>`.
   - `restore_clue(state, seat, clue_id)`:
     1. Pops matching `DismissedClue` with `snapshot: Some(record)` from `dismissed_clues`, re-inserts `record` into active `clues` (preserving its already-generated `Ready` images at `$0` cost), saves `live-state.json`, calls `sync_clue_board`, and emits `SEAT clue restored seat=<seat> clue=<clue_id>`.
     2. Returns `SeatError::UnknownClue { clue }` if already evicted or restored.
   - **Broadcast:** Because `apply_scene_changes` updates the shared `TvScene` snapshot immediately, the TV widget and every seated phone receive the updated Clues board automatically on their next frame poll.

---

## 5. Click-to-Inspect UI & Deletion Ergonomics (Phone & TV)

### 5.1 Phone `Clues` Tab (`df-playground/src/pages/screens.rs`, `phone_kit/page.rs`, `phone_kit/draw/page.rs`, `assets/playground/phone.css`)

Extend `PickCard` (`phone_kit/page.rs:24–50`) with an optional compact media badge (`#[serde(default, skip_serializing_if = "Option::is_none")] pub badge: Option<String>`) rendered in the top-right corner of `.ph-pcard-art` (`.ph-pcard-badge`) so it never collides with `PickCard::mark` (`"On the table"`, `"Worked out"`, `"Updated"`):

- **Thumbnail:** Uses `note.primary_picture()`. When `ready == 0 && generating > 0`, renders a dark-glass developing frame (`.ph-pcard-art.ph-pcard-developing`) with `Glyph::Book` and a gentle pulsing sheen (CSS animation, no `prefers-reduced-motion`).
- **Photo count badge (`.ph-pcard-badge`):**
  - `ready == 1 && generating == 0` -> `"1 photo"`
  - `ready > 1 && generating == 0` -> `format!("{ready} photos")` (e.g. `"3 photos"`)
  - `ready > 0 && generating > 0` -> `format!("{ready}/{} photos", ready + generating)`
  - `ready == 0 && generating > 0` -> `"Developing..."`
  - `ready == 0 && generating == 0` -> `None` (clean text clue card; still 100% tappable to inspect!)
- **Tapping any clue card** dispatches `PageTap::Clue(note.id.clone())`, opening the full-screen `.ph-clue-viewer` gallery overlay.
- **Fast Multi-Clue Cleanup & Undo Banner (`ALPHA-126`):**
  - Top of the `Clues` page includes a compact `"Manage clues"` / `"Done"` toggle button (`PageTap::ManageClues(bool)`) when `board.notes.len() > 0`.
  - In normal browsing mode, tapping a card always opens the gallery (zero accidental deletes).
  - In **Manage mode** (`PagesUi::managing_clues == true`), each clue card displays a crisp `"Remove"` action pill (with 1-tap inline `"Tap again to remove"` confirmation state per card via `PagesUi::confirm_delete_clue: Option<String>`) so players can tidy up multiple resolved clues in seconds during a 3-hour session.
  - Whenever a clue is deleted (either from Manage mode or from inside the lightbox), an inline **Undo banner** renders at the top of the `Clues` tab:
    - Notice text: `Removed "<Clue Title>".`
    - Secondary action button: **`"Undo"`** (`PageTap::RestoreClue(id)`) + quiet `"Dismiss"` (`PageTap::ClearDeletedBanner`).
    - Auto-clears on navigating away from `Clues` or when restored.

### 5.2 Phone Click-to-Inspect Multi-Image Lightbox (`screens.rs`, `app/pages.rs`, `view/look.rs`, `assets/playground/phone.css`)

Reuse and extend the existing `.ph-clue-viewer` (`app/pages.rs:367–445`, `screens.rs:1721–1778`) and `LookViewer` (`view/look.rs:39–101`) — **zero parallel modal implementation**:

1. **Client UI State (`PagesUi`, `screens.rs:532–548`):**
   - Keep `pub clue: Option<String>` (active clue id).
   - Add:
     - `pub clue_image: Option<String>` (selected `ClueImage::id` inside the opened clue; reset to `None` when opening a clue so it auto-selects the first `Ready` image or index `0`),
     - `pub managing_clues: bool` (`ALPHA-126` quick-tidy toggle),
     - `pub confirm_delete_clue: Option<String>` (`ALPHA-126` inline 2-tap confirmation guard),
     - `pub last_deleted_clue: Option<(String, String)>` (`(clue_id, title)` driving the `"Undo"` banner).
   - Add `PageTap` variants:
     - `PageTap::ClueImage { clue: String, image: String }` (`pages:clue-img-<clue>.<image>`, matching the `.` separator convention of `PageTap::Buy` at `screens.rs:440`),
     - `PageTap::ShowClue { clue: String, image: Option<String> }` (`pages:show-clue-<clue>` or `pages:show-clue-<clue>.<image>`),
     - `PageTap::ManageClues(bool)` (`pages:manage-clues-on` / `pages:manage-clues-off`),
     - `PageTap::ConfirmDeleteClue(String)` (`pages:confirm-delete-clue-<id>`),
     - `PageTap::CancelDeleteClue` (`pages:cancel-delete-clue`),
     - `PageTap::DeleteClue(String)` (`pages:delete-clue-<id>`),
     - `PageTap::RestoreClue(String)` (`pages:restore-clue-<id>`),
     - `PageTap::ClearDeletedBanner` (`pages:clear-deleted-clue`).

2. **Extended `ClueViewer` (`screens.rs:1721–1778`):**
   ```rust
   #[derive(Debug, Clone, PartialEq)]
   pub struct ClueThumb {
       pub id: String,
       pub media: Option<String>,
       pub status: ClueImageStatus,
       pub selected: bool,
       pub action: String,
   }

   #[derive(Debug, Clone, PartialEq)]
   pub struct ClueViewer {
       pub id: String,
       pub viewer: LookViewer,
       pub active_status: ClueImageStatus,
       pub has_images: bool,
       /// Caption of the currently selected evidence photo (if any).
       pub caption: Option<String>,
       /// Full living summary of the clue.
       pub text: String,
       /// Thumbnail strip populated when the clue has >= 2 images.
       pub thumbs: Vec<ClueThumb>,
       pub confirming_delete: bool,
       pub problem: Option<String>,
   }
   ```

3. **Navigation, Gestures, Delete Confirmation & Graceful States:**
   - **Multi-image clue (`images.len() > 1`):**
     - `viewer.previous` / `viewer.next` step between **this clue's evidence images** (`PageTap::ClueImage`), so both the on-screen chevron buttons AND the existing horizontal swipe gesture (`app/look.rs:524–545`) glide seamlessly between photos `1 -> 2 -> 3`!
     - `viewer.index` / `viewer.count` show `Photo 2 of 3` in `.ph-viewer-label`.
     - Thumbnail switcher bar (`.ph-clue-thumbs`, horizontal scroll, `52x52px` chamfered tiles) sits cleanly between the stage and `.ph-clue-words`; active tile has `.ph-clue-thumb-active` gold rim and `aria-current="true"`.
   - **Single-image or text-only clue (`images.len() <= 1`):**
     - `viewer.previous` / `viewer.next` step to adjacent clues on the board (preserving existing single-image clue browsing ergonomics), labeled `Clue 2 of 4`.
   - **Double-tap zoom:** Already wired via `CLUE_GESTURES` (`app/pages.rs:291–299, 438–443`) on `.ph-viewer-frame` when an image is `Ready`.
   - **Graceful `Generating` state:** When `active_status == Generating`, `paint_clue_viewer` inserts `.ph-clue-stage-state` inside `.ph-viewer-frame` (chamfered glass emblem + `"Developing evidence photograph..."`), while still displaying the caption and full clue summary below. As soon as the background image finishes and arrives in the next frame poll, `CLUE_VIEWER_MARK` changes and swaps in the real signed image in place (`data-redrawn`, no re-entrance flash).
   - **Graceful `Failed` / text-only state:** Renders a crisp `.ph-clue-text-card` dossier frame inside `.ph-viewer-frame` with the clue glyph, title, and `"Visual evidence unavailable"` (if `Failed`) or clean dossier styling (if text-only), so clicking any clue always opens a rich inspection view.
   - **Dock actions:**
     - Normal state: `"Show on the table"` (`PageTap::ShowClue { clue, image_id }`), `"Take it off the table"` (when a clue is projected), and `"Remove clue"` (`ButtonKind::Secondary` / muted danger, `PageTap::ConfirmDeleteClue(id)`).
     - Confirming state (`confirming_delete == true`): swaps the dock cleanly to **`"Confirm remove"`** (`PageTap::DeleteClue(id)`) + `"Cancel"` (`PageTap::CancelDeleteClue`) — zero browser `confirm()` popups, pure Rust state.
     - Upon `DeleteClue` success: closes the lightbox (`state.ui.clue = None; state.ui.confirm_delete_clue = None;`), sets `state.ui.last_deleted_clue = Some((id, title))`, and repaints the `Clues` tab with the `"Undo"` banner ready.
   - Header `← Back` and browser back already close the lightbox cleanly (`app/pages.rs:188–201`, also clearing `confirm_delete_clue`).

4. **Mobile Grid Layout (`.ph-clue-viewer`, `assets/playground/phone.css:1062–1068`):**
   - `grid-template-rows: auto minmax(0, 1fr) auto auto auto;` (header, image stage, optional `.ph-clue-thumbs` strip, `.ph-clue-words` caption + summary, `.ph-viewer-dock`).
   - Verified at `360x740` and `390x844` so long summaries scroll inside `.ph-clue-words` (`max-height: 24vh; overflow-y: auto`) without pushing the dock off-screen.

### 5.3 TV Clues Widget & Evidence Reveal (`kit/draw/clue_board.rs`, `view/clues.rs`, `assets/playground/kit.css`, `theme.css`)

1. **TV Clue Board (`.kit-clues`, `kit/draw/clue_board.rs:56–95`):**
   - Keeps the compact left-column glass board uncluttered and preserves `board_covers` face/bubble avoidance (`clues.rs:238–243`).
   - Wraps `.kit-note-picture` in `.kit-note-media` when `ready_count > 1` or `generating_count > 0`:
     - `ready_count > 1` -> small gold corner counter `.kit-note-photo-count` (`"3"`).
     - `ready_count == 0 && generating_count > 0` -> quiet pulsing dark-glass frame `.kit-note-developing`.
   - When a background image transitions `Generating -> Ready`, `board_identity()` changes -> the TV board opens gently for `CLUE_BOARD_OPEN_MS` with `clue-settled` on existing notes so players notice the new evidence photograph on the TV without covering the scene plate.
   - When a clue is deleted (`ALPHA-126`), it disappears immediately from `.kit-clues` (or the entire board hides cleanly on `SceneChange::ClearClues {}` if it was the last clue).
2. **TV Full-Screen Evidence Reveal (`.tv-shown-clue`, `view/clues.rs:139–172`, `assets/playground/theme.css:2993–3009`):**
   - When a phone taps `"Show on the table"` (`SeatAction::ShowClue { clue, image_id }`), `view::clues::shown(document, clues, shown_clue, shown_clue_image)` resolves the selected `ClueImage` (or first `Ready` image) and displays:
     - Full-fitted evidence image (`.tv-shown-clue-image`) with signed `?ml=...` URL (or a clean parchment dossier card if text-only / still generating),
     - If `images.len() > 1`, a subtle pill badge (`.tv-shown-clue-counter`, e.g. `"Evidence 2 of 3"`) plus compact indicator dots below the frame,
     - Clue title (`.tv-shown-clue-name`), per-image caption (`.tv-shown-clue-caption`), and clue summary (`.tv-shown-clue-detail`).
   - **Optional local TV click-to-inspect (desktop/touch TVs):** Clicking a `.kit-note` on the TV sets a lightweight client-local `TvLocalClueInspect { clue_id, image_index }` overlay rendered via the exact same `shown()` helper (clicking the photo advances to the next photo of that clue; clicking the backdrop closes it). Any authoritative phone `ShowClue` / `CloseClue` / `DeleteClue` or scene change clears local TV inspection so phones remain authoritative in living-room play.

---

## 6. Exact Implementation Plan & Test Matrix

### 6.1 File-by-File Implementation Plan

| Increment | Files to Create / Modify | Concrete Changes |
| :--- | :--- | :--- |
| **1. Shared Wire, Persistence & Clue Deletion API** | `crates/df-playground/src/limits.rs`<br>`crates/df-playground/src/clues.rs`<br>`crates/df-playground/src/fixture.rs`<br>`crates/df-playground/src/scene.rs`<br>`crates/df-playground/src/scene_apply.rs`<br>`crates/df-playground/src/overlay/changes.rs`<br>`crates/df-playground/src/seat/wire.rs`<br>`crates/df-table-host/src/media_library.rs`<br>`crates/df-table-host/src/playground.rs`<br>`crates/df-table-host/src/seat/routes.rs`<br>`crates/df-table-host/src/seat/live_state.rs`<br>`crates/df-table-host/src/narrative/clues.rs` *(new)* | Add `MAXIMUM_CLUE_IMAGES`, `ClueImageStatus`, `ClueImage`, `ClueNote::images` + `updated` + `primary_picture()` + `display_images()`, updated `board_identity()` & `check()`. Extend `media_problem` & `needs_media_check` to validate `note.images[*].media`. Add optional `image_id` on `SeatAction::ShowClue` / `SceneChange::ShowClue`, `shown_clue_image` on `TvScene`, plus `SeatAction::DeleteClue` / `RestoreClue` (and thin `DELETE /play/seat/clues/{clue_id}` alias) handling `ClearClues` + `ClearShownClue` + `live-state.json` persistence. Add `ClueRecord`, `ClueImageRecord`, `DismissedClue`, `ClueStore`, and backward-compatible `live-state.json` migration + crash reconciliation. |
| **2. Image Purpose, Closed Schema & Metered Queue** | `crates/df-table-host/src/imagegen/model.rs`<br>`crates/df-table-host/src/imagegen/cli.rs` *(if exhaustive)*<br>`crates/df-table-host/src/narrative/clue_images.rs` *(new)*<br>`crates/df-table-host/src/narrative/turn_loop.rs`<br>`crates/df-table-host/src/narrative.rs` | Add `Aspect::SQUARE` and `Purpose::Evidence` (`1:1`, tabletop prop direction). Build `ClueImageQueue` (1 concurrent worker owned by `DmSessionHandle`, pre-flight `SessionSpendLedger` check + low-pool floor + `ImageGenerator::start` exact `SPEND` commit, active-clue check before render so deleted clues spend `$0`, dedupe by `(clue_key, view_key)`, caps `3/clue`, `3/turn`, `12/session`, photorealistic 35mm prop prompt builder). Upgrade `StorytellerTurn` + `storyteller_turn_schema()` + `STORYTELLER_TURN_INSTRUCTION` + `build_turn_facts` (`active_clues` + `dismissed_clues`) with `clue_updates` + `reopen_dismissed` anti-re-spam gate (main turn and post-roll followup). |
| **3. Phone Multi-Image Gallery & Delete/Undo UI** | `crates/df-playground/src/phone_kit/page.rs`<br>`crates/df-playground/src/phone_kit/draw/page.rs`<br>`crates/df-playground/src/pages/screens.rs`<br>`crates/df-playground/src/app/pages.rs`<br>`crates/df-playground/src/view/look.rs`<br>`assets/playground/phone.css` | Add `PickCard::badge` + `.ph-pcard-badge` photo-count/developing chip on Phone Clues cards. Add `PagesUi` fields (`clue_image`, `managing_clues`, `confirm_delete_clue`, `last_deleted_clue`) and `PageTap` variants (`ClueImage`, `ManageClues`, `ConfirmDeleteClue`, `CancelDeleteClue`, `DeleteClue`, `RestoreClue`, `ClearDeletedBanner`). Implement multi-image `ClueViewer` with thumbnail strip, per-image caption, intra-clue prev/next + swipe, double-tap zoom, graceful `Generating` / `Failed` / text-only placeholders, 2-step delete confirmation, Manage mode, and instant `"Undo"` banner. Zero `prefers-reduced-motion`. |
| **4. TV Board, Full-Screen Reveal & Docs** | `crates/df-playground/src/kit/draw/clue_board.rs`<br>`crates/df-playground/src/view/clues.rs`<br>`crates/df-playground/src/view/tv.rs`<br>`assets/playground/kit.css`<br>`assets/playground/theme.css`<br>`planning/built-interfaces.md` | Add `.kit-note-photo-count` and `.kit-note-developing` on TV Clue Board tiles. Extend `view::clues::shown` for `shown_clue_image`, `"Evidence X of Y"` badge, per-image caption, and optional local TV click-to-inspect cycle. Document new interfaces in `planning/built-interfaces.md` and bump SemVer per `AGENTS.md`. |

### 6.2 Verification & Test Matrix

| Layer | Test Cases | Verification Gate |
| :--- | :--- | :--- |
| **`df-playground` unit tests** (`clues_tests.rs`, `pages_tests.rs`, `draw_plan_tests.rs`, `scene_tests/slots.rs`) | 1. Backward compatibility: legacy `ClueNote` JSON (without `images`/`updated`) deserializes cleanly; `display_images()` synthesizes 1 cover item from `picture`.<br>2. Multi-image `ClueNote`: `board_identity()` changes when `Generating -> Ready`, when a 2nd/3rd image is appended, or when caption changes; `check()` rejects duplicate `ClueImage::id`, invalid `media` name, or `> MAXIMUM_CLUE_IMAGES`.<br>3. `ClueViewer`: 0-image clue renders text dossier; 1-image clue keeps clue-to-clue prev/next; 3-image clue wires prev/next to `PageTap::ClueImage`, populates 3 `ClueThumb`s with correct `selected`, and passes active `image_id` to `PageTap::ShowClue`.<br>4. `Clues` page cards: verify badge text (`"Developing..."`, `"1 photo"`, `"3 photos"`, `"2/3 photos"`, none for text-only).<br>5. Delete & Undo UI state (`ALPHA-126`): `ConfirmDeleteClue` switches dock to `"Confirm remove"` / `"Cancel"`, `DeleteClue` clears active viewer and shows `"Undo"` banner, `ManageClues` toggles per-card remove controls.<br>6. `shown_clue_differs` detects `shown_clue_image` switch on the same clue id. | `cargo test -p df-playground` + `wasm` target check |
| **`df-table-host` unit & integration tests** (`narrative_tests.rs`, `imagegen/model_tests.rs`, `media_links_tests.rs`, `seat_tests.rs`, `live_state.rs` tests) | 1. `Purpose::Evidence` has `default_aspect() == Aspect::SQUARE` (`1:1`), `from_key("evidence") == Some(Purpose::Evidence)`, and prompt fits `MAXIMUM_SENT_TEXT_CHARS`.<br>2. Closed schema test: `storyteller_turn_schema()` enforces `additionalProperties: false` and `required` on `clue_updates`, `reopen_dismissed`, and `visual_evidence`; zero keyword heuristics.<br>3. Upsert & dedupe: revisiting `clue_key` updates `summary` in place, preserves existing `images`, ignores duplicate `view_key`, appends new distinct `view_key` up to `3/clue`.<br>4. Cost & pool guardrails (`ALPHA-100`): with `FakeBackend` + enforced `SessionSpendLedger`: (a) funded pool generates image, records exact `SPEND` line, updates `Generating -> Ready`, syncs `ClueBoard`; (b) pool below `$0.25` floor skips image cleanly (`NARRATIVE clue_image_skipped reason=low_pool`), spends `$0`, and still publishes the text clue; (c) 13th image in session is capped (`reason=session_cap`); (d) backend failure transitions `Generating -> Failed` and releases reservation.<br>5. Clue deletion, anti-re-spam & Undo (`ALPHA-126`): (a) `SeatAction::DeleteClue` (and `DELETE /play/seat/clues/{id}`) removes clue, persists `live-state.json`, clears `shown_clue` if projected, and emits `SceneChange::ClearClues` when deleting the last clue; (b) queued image job for a deleted clue is skipped before calling backend (`$0`); (c) next turn emitting same `clue_key` with `reopen_dismissed=false` is suppressed, while `reopen_dismissed=true` reopens it cleanly; (d) `SeatAction::RestoreClue` brings back the clue and its already-rendered photos at `$0` cost.<br>6. Restart migration: legacy `live-state.json` with `story_leads: Vec<String>` upgrades cleanly into `Vec<ClueRecord>`; in-flight `Generating` image present on disk promotes to `Ready`, missing file recovers to `Failed`; `dismissed_clues` survives restart.<br>7. Signed media links: `/play/frame` and `/tv/frame` responses containing a 3-image `ClueNote` emit HMAC-SHA256 `?ml=...` tokens in `X-DF-Media-Links` for all 3 `images[*].media` filenames; unsigned fetch returns `403`. | `cargo test -p df-table-host` |
| **Live Browser / Visual Evaluation** (Playwright / Headless Chrome on desktop TV `1280x720` + mobile `390x844` & `360x740`) | 1. Discover a 1-image clue and a multi-image (2–3 photo) clue in live play -> observe `"Developing..."` shimmer transition live to crisp 35mm evidence photo thumbnails with `"3 photos"` badge.<br>2. Tap clue card -> inspect lightbox at `390x844`: verify thumbnail strip switching, prev/next buttons, horizontal swipe, double-tap zoom, caption + summary readability, zero overflow, and `← Back` / close.<br>3. Tap `"Show on the table"` on photo #2 -> verify TV `.tv-shown-clue` displays photo #2 with `"Evidence 2 of 3"` badge and caption, and `"Take it off the table"` dismisses it.<br>4. Delete a clue from lightbox (2-step confirm) -> verify it vanishes from phone & TV immediately, `"Undo"` banner restores it with its photos intact, then delete the last clue and verify TV Clue Board hides cleanly (`ClearClues`).<br>5. Verify every clue image request carries valid `?ml=...` query param (`HTTP 200`, `naturalWidth > 0`) and zero console errors. | Visual inspection + running-output checks (`ADR 0005`) |

---

## 7. Addendum: Unlimited Clues & Combine / Consolidate Clues (`ALPHA-135`)

### 7.1 Lifting the 8-Clue Eviction Cap (Unlimited Storage, Bounded Prompt)

- **Remove silent 8-lead eviction (`crates/df-table-host/src/narrative/turn_loop.rs:72, 2415–2417, 2465`):** Replace `MAXIMUM_STORY_LEADS = 8` truncation/draining with unbounded active campaign storage in `ClueStore` and `live-state.json` (still bounded at the wire/memory layer by `MAXIMUM_CLUE_NOTES` in `crates/df-playground/src/limits.rs:128`, raised from `1_000` only if needed — `1_000` is already effectively unlimited for a tabletop campaign, and `MAXIMUM_CLUE_IMAGES` raised to `32` so combined multi-clue galleries never hit a tight per-card ceiling).
- **Board & Phone Projection:** Phones display the full active clue list (scrollable grid with `"Active"` / `"Worked out"` filter pills once `notes.len() > 8`); the TV `.kit-clues` left-column widget renders the newest `CLUE_NOTES_BEFORE_COMPACT` (`5`) compactly with a quiet `"+N more on phones"` footer pill when the table holds many clues so the TV scene plate stays uncluttered.
- **Bounded Storyteller Context (`build_turn_facts`):** Feed a crisp working window into `adventure.active_clues` (`STORYTELLER_CLUE_WINDOW = 16`, prioritizing non-`worked_out` and most recently updated clues, with full `summary` + `image_views`) plus a compact `archived_clue_index` (`[{ clue_key, title }]`, capped at `48`) so LLM prompt tokens stay constant even in a 50-clue campaign while preventing duplicate clue creation.

### 7.2 Combine / Consolidate Clues (`SeatAction::CombineClues` + Multi-Select UI)

- **Server Contract (`crates/df-playground/src/seat/wire.rs`, `crates/df-table-host/src/seat/routes.rs`):**
  - Primary seat action on `POST /play/seat/action` (plus optional thin `POST /play/seat/clues/combine` alias delegating to the same handler):
    ```rust
    SeatAction::CombineClues {
        said: u64,
        clue_ids: Vec<String>,              // >= 2 distinct active clue IDs
        #[serde(default)] merged_title: Option<String>,
        #[serde(default)] merged_summary: Option<String>,
    }
    // -> SeatOutcome::CluesCombined { clue: String, merged_count: usize }
    SeatAction::UndoCombineClues { said: u64, merge_id: String }
    // -> SeatOutcome::CombineUndone { restored: usize }
    ```
  - **Merge Rules (`ClueStore::combine_clues`, deterministic & `$0` cost):**
    1. Validate `clue_ids.len() >= 2`, all unique and present in active `clues` (else `SeatError::UnknownClue`).
    2. Build one unified `ClueRecord` keeping the first/newest clue's `id` (or generated `merged-<hash>`) with:
       - `title`: trimmed `merged_title` if provided, else the primary clue's `title`,
       - `summary`: trimmed `merged_summary` if provided, else the distinct source summaries cleanly joined (`" • "` / newline bullets, deduplicated),
       - `facts`: chronological union of all source `KnownFact`s (sorted by `turn`, deduplicated),
       - **`images`: full ordered union of ALL attached `ALPHA-125` `ClueImageRecord`s across every source clue** (preserving `Ready` media filenames, captions, and any in-flight `Generating` jobs — deduplicated by `media`/remapped unique `id` so zero evidence photos are ever lost, up to wire `MAXIMUM_CLUE_IMAGES`),
       - `merged_source_ids: Vec<String>` recorded on `ClueRecord` (and source IDs aliased in `ClueStore` so future Storyteller updates targeting an absorbed `clue_key` upsert directly into the merged clue instead of spawning a duplicate!),
       - `worked_out`: `true` only if all source clues were `worked_out`; `updated_turn`: current turn.
    3. Record a bounded `CombinedClueUndo { merge_id, combined_id, originals: Vec<ClueRecord> }` entry (last `8` merges persisted in `live-state.json`) so **`Undo`** restores every original clue and its exact images instantaneously at `$0`.
    4. Persist `live-state.json`, update `shown_clue` to the merged `id` if one of the sources was projected on TV, and broadcast `sync_clue_board` to TV and all phones immediately.
- **Phone `"Manage clues"` Multi-Select UX (`screens.rs`, `app/pages.rs`, `phone.css`):**
  - Reuse the `ALPHA-126` `"Manage clues"` mode (`PagesUi::managing_clues`) by adding `selected_clues: Vec<String>` and `PageTap::ToggleSelectClue(String)` / `PageTap::CombineSelectedClues` / `PageTap::UndoCombine(String)`.
  - Tapping cards in Manage mode toggles gold selection checkboxes (`.ph-pcard-on`); once `>= 2` clues are selected, a sticky bottom bar shows **`"Combine (N)"`** (with optional inline title edit input defaulted to the primary clue's title) alongside `"Cancel"`.
  - After combining, the `Clues` tab exits Manage mode and displays an inline banner: `Combined N clues into "<Title>".` + **`"Undo"`** (`UndoCombineClues`), matching the `ALPHA-126` deletion undo flow.
- **Additional Test Coverage (`df-playground` & `df-table-host`):**
  1. Adding `25+` clues persists all `25` in `live-state.json` with zero eviction while `build_turn_facts` stays bounded to `STORYTELLER_CLUE_WINDOW`.
  2. `CombineClues` merges 3 clues (with `1 + 2 + 1 = 4` photos), preserves all 4 signed `?ml=...` evidence images in the combined lightbox, redirects a later Storyteller update referencing an absorbed `clue_key` into the merged clue, and `UndoCombineClues` restores all 3 original clues intact at `$0`.

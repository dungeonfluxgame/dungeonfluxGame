//! Live TV scene-plate rendering, continuity, cancellation, and background SAM3 scanning for
//! opening scenes and Storyteller turns (`ALPHA-019`, `ALPHA-036`, `ALPHA-040`, `ALPHA-043`,
//! `ALPHA-045`).
//!
//! Uses DungeonFlux's house photography style (`BriefStyle::default()`), hero visual descriptions
//! from `assets/playground/look/studio.json` (`LookStudio::locked_look`), seated hero reference
//! sheets (`ref-*.png`, falling back to `portrait-*.png`), native OpenAI/Codex landscape framing
//! (`1536x1024`, 3:2), edit-from-previous-plate continuity when staying in the same location,
//! stale-job abort/discard on rapid scene shifts, and non-blocking SAM3 scanning on completion.

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::task::JoinHandle;

use df_campaign::table_link::descriptor::ProviderCapability;
use df_imagery::cast_sheet::{
    CAST_SHEET_AVOID_TERMS, CAST_SHEET_REFERENCE_DIRECTION, CastEntry, CastRole, CastSheetOptions,
    DEFAULT_GUTTER_PX, MAXIMUM_CAST_ENTRIES, STUDIO_MATTE_RGB, build_cast_sheet_with_options,
    cast_sheet_cache_key_with_options,
};
use df_imagery::prompt_budget::{
    PromptBudgetConfig, ScenePromptSections, compose_scene_prompt, per_character_budget_chars,
    truncate_at_word_boundary,
};
use df_imagery::sheet_view::SheetView;
use df_playground::fixture::PlateKind;
use df_playground::lobby::change::{RoleplayEdit, ScreenEdit};
use df_playground::lobby::model::BubbleTone;
use df_playground::overlay::{Edit, Glyph};
use df_playground::scene::{ImageSlot, SceneChange, StoryboardInset, VisualDisplayMode};
use df_scene_layout::{CharacterCue, CueKind, SceneLayout};

use super::story_spine::WorldClock;
use super::turn_loop::SceneNpc;
use super::{MusicMood, clean_phrase};
use crate::imagegen::model::{PictureSize, SheetPick};
use crate::imagegen::{Aspect, ImageGenerator, ImageRequest, JobState, JobView, Purpose};
use crate::locate::{
    CharacterRequest, IdentifyRequest, LAYOUT_DIRECTORY, LocateRequest, SCAN_BACKEND_VARIABLE,
    ask_identity, check_picture_name, identity_submission, prepare_identity, scan_picture_metered,
    store_identification,
};
use crate::look::LookStudio;
use crate::media_library::media_directory;
use crate::movement::brief::BriefStyle;
use crate::speech::Speech;
use crate::state::AppState;
use crate::world::atlas::{
    CachedPlate, MAXIMUM_ZONES_PER_ROOM, PartyStaging, RoomBlueprint, RoomState,
};

/// TV banner shown while the opening scene plate is rendering.
pub(super) const PAINTING_SCENE_TITLE: &str = "Painting the scene...";
/// TV banner shown while a subsequent turn's scene plate is rendering.
pub(super) const UPDATING_SCENE_TITLE: &str = "Updating the scene...";
/// Maximum time waited for one live scene-plate render before releasing the waiter task.
pub(super) const SCENE_PLATE_TIMEOUT: Duration = Duration::from_secs(180);
/// Maximum time waited for one fast 1:1 living-storyboard beat inset render.
const BEAT_INSET_TIMEOUT: Duration = Duration::from_secs(120);
/// Maximum focal character/NPC reference pictures attached to one beat inset render.
const MAXIMUM_BEAT_INSET_REFS: usize = 2;
/// Maximum characters kept in a beat inset's caption pill on the shared TV.
const MAXIMUM_INSET_CAPTION_CHARS: usize = 96;
/// Maximum time waited for one background NPC portrait render (`ALPHA-113`).
const NPC_PORTRAIT_TIMEOUT: Duration = Duration::from_secs(120);
/// Maximum new background NPC portrait jobs spawned on a single turn (`ALPHA-113`).
pub(super) const MAXIMUM_NPC_PORTRAITS_PER_TURN: usize = 2;
/// Maximum renamed NPC alias entries tracked per session plate slot (`ALPHA-144`, `ALPHA-145`).
const MAXIMUM_SPEAKER_ALIASES: usize = 64;
/// Maximum historical aliases retained per renamed NPC slug (`ALPHA-144`).
const MAXIMUM_ALIASES_PER_SPEAKER: usize = 8;
/// Maximum character length of one hero or NPC visual condition clause injected into scene-plate
/// prompts (`ALPHA-141`).
const MAXIMUM_VISUAL_CONDITION_CHARS: usize = 160;
/// Safe prompt length cap well below backend text limits (4,000 chars) so room blueprints,
/// seated heroes, gaze/eye-line direction, and photorealism closing rules are never clipped
/// (`ALPHA-068`, `ALPHA-122`).
pub(super) const MAXIMUM_SCENE_PROMPT_CHARS: usize = 3_400;
/// Gaze, eye-line, and focal-point composition directive preserved in every scene-plate prompt
/// (`ALPHA-122`).
pub(super) const HOUSE_EYE_LINE_DIRECTION: &str = concat!(
    "Gaze & focal point: every visible hero and NPC directs their eye-line, head turn, and ",
    "body posture naturally toward the scene's active focal person, speaking character, focal ",
    "object, or point of tension—never staring blankly off-camera or at unrelated walls or ",
    "empty corners."
);
/// Default standing/non-seated posture directive preserved in every scene-plate prompt so the
/// image generator never spontaneously seats standing heroes around an invented table
/// (`ALPHA-123`).
pub(super) const HOUSE_POSTURE_DIRECTION: &str = concat!(
    "Posture & staging: keep characters in the exact posture described by current action and ",
    "staging—standing on foot by default, never spontaneously seated around a table unless ",
    "explicitly stated."
);
/// Photorealistic live-action 35mm closing directive appended to every scene-plate prompt
/// (`ALPHA-068`).
const HOUSE_PHOTOREALISM_CLOSING: &str = concat!(
    "Unretouched live-action period drama film still shot on real 35mm film; ",
    "natural skin pores, fine organic grain, matte worn wool/linen/wood, authentic ",
    "practical light. Strictly NOT a painting, illustration, concept art, digital art, ",
    "anime, or 3D CGI render. Strictly PG-13 with no explicit content."
);
/// Character cap on per-turn `visual_beat` inside [`build_room_plate_prompt`] so locked room
/// blueprint details and house closing rules are never crowded out.
const MAXIMUM_VISUAL_BEAT_CHARS: usize = 320;
/// Character cap on each hero's inline visual summary inside `append_party_visuals` so verbose
/// Look Studio paragraphs never starve room staging, occupants, or blueprint body text (full hero
/// reference sheets `ref-*.png` are attached as image inputs; `ALPHA-123`).
pub(super) const MAXIMUM_HERO_INLINE_CHARS: usize = 180;
/// Native OpenAI/Codex landscape dimensions (`1536x1024` = `3:2`) so delivered plates match
/// requested framing without reshaping or distortion.
const NATIVE_LANDSCAPE_WIDTH_PX: u32 = 1_536;
const NATIVE_LANDSCAPE_HEIGHT_PX: u32 = 1_024;
/// Default cooldown turns when staying in the same location (`DF_SCENE_PLATE_COOLDOWN_TURNS`).
pub(super) const DEFAULT_SCENE_PLATE_COOLDOWN_TURNS: u64 = 1;
/// Default periodic refresh cadence in turns (`DF_SCENE_PLATE_CADENCE_TURNS`; `0` disables forced
/// periodic refreshes while still rendering on location changes and explicit model requests).
pub(super) const DEFAULT_SCENE_PLATE_CADENCE_TURNS: u64 = 3;
/// Default minimum elapsed seconds before an automatic same-location plate refresh triggers
/// (`DF_SCENE_PLATE_INTERVAL_SECS`; `0` disables time-based periodic refreshes; `ALPHA-059`).
pub(super) const DEFAULT_SCENE_PLATE_INTERVAL_SECS: u64 = 60;
/// Default idle-table cutoff in seconds after which wall-clock scene-plate refreshes pause so
/// abandoned tables never burn image credits (`DF_SCENE_PLATE_IDLE_CUTOFF_SECS`; `0` disables;
/// `ALPHA-067`).
pub(super) const DEFAULT_SCENE_PLATE_IDLE_CUTOFF_SECS: u64 = 300;
/// Environment variable overriding same-location scene-plate cooldown turns (default `1`).
pub(super) const SCENE_PLATE_COOLDOWN_TURNS_ENV: &str = "DF_SCENE_PLATE_COOLDOWN_TURNS";
/// Environment variable overriding periodic scene-plate refresh cadence turns (default `3`).
pub(super) const SCENE_PLATE_CADENCE_TURNS_ENV: &str = "DF_SCENE_PLATE_CADENCE_TURNS";
/// Environment variable overriding time-based scene-plate refresh interval in seconds
/// (default `60`, `0` disables).
pub(super) const SCENE_PLATE_INTERVAL_SECS_ENV: &str = "DF_SCENE_PLATE_INTERVAL_SECS";
/// Environment variable overriding the idle-table cutoff for wall-clock plate refreshes in
/// seconds (default `300`, `0` disables; `ALPHA-067`).
pub(super) const SCENE_PLATE_IDLE_CUTOFF_SECS_ENV: &str = "DF_SCENE_PLATE_IDLE_CUTOFF_SECS";
/// Environment variable toggling background SAM3 plate scanning (default `true`).
pub(super) const SCENE_SAM3_ENABLED_ENV: &str = "DF_SCENE_SAM3_ENABLED";
/// Environment variable selecting the TV scene visual pipeline strategy (default `composition`).
pub const SCENE_VISUAL_STRATEGY_VARIABLE: &str = "DF_SCENE_VISUAL_STRATEGY";

/// Empty-foreground environment framing directive enforced on every
/// [`SceneVisualStrategy::Composition`] background plate so characters are staged cleanly as
/// foreground cutouts without diffusion-baked people, giant faces, or oversized props (`V-ART02`).
pub(super) const COMPOSITION_EMPTY_ENVIRONMENT_DIRECTION: &str = concat!(
    "Empty environment backdrop plate for live foreground character cutouts: shoot at true ",
    "eye-level human-scale architectural perspective (camera ~5.5 ft / 1.65 m off the ground, ",
    "wide architectural establishing lens) with clear, open, unobstructed ground, cobblestones, ",
    "or floorboards across the lower-middle foreground so full-body human-height characters can ",
    "stand naturally on the floor. Strictly NO people, NO heroes, NO NPCs, NO faces, NO portraits, ",
    "NO departing figures, and NO duplicate characters anywhere in the foreground or midground ",
    "(the live cutout cast is composited on top of this empty set). Keep all tables, counters, ",
    "bars, signs, charter boards, parchment notices, and wax seals at realistic human-scale ",
    "distance—NEVER macro close-ups, NEVER giant countertops, NEVER giant wax seals, and NEVER ",
    "oversized foreground props dominating behind the cast."
);

/// Negative-prompt avoidance terms appended in [`SceneVisualStrategy::Composition`] mode so
/// background plates keep the foreground/midground strictly clear of people, faces, and
/// oversized macro props (`V-ART02`).
const COMPOSITION_AVOID_TERMS: &[&str] = &[
    "people",
    "person",
    "characters",
    "heroes",
    "npcs",
    "crowd",
    "pedestrians",
    "merchants",
    "bystanders",
    "foreground figures",
    "midground figures",
    "foreground silhouettes",
    "duplicate characters",
    "portraits",
    "faces",
    "giant faces",
    "hands",
    "macro close-up",
    "oversized props",
    "giant countertop",
    "giant wax seal",
];

/// High-level TV scene visual rendering strategy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SceneVisualStrategy {
    /// A-Tier storybook strategy: environment-only background plates with zero characters baked
    /// in, paired with foreground character cutouts.
    #[default]
    Composition,
    /// B-Tier strategy: full-screen reference-conditioned multi-character scene plates with SAM3
    /// speaker scanning.
    FullScreenReference,
}

impl SceneVisualStrategy {
    /// Canonical snake_case identifier for logs and telemetry.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Composition => "composition",
            Self::FullScreenReference => "full_screen_reference",
        }
    }

    /// Returns `true` when the A-Tier environment-only composition strategy is active.
    #[must_use]
    pub const fn is_composition(self) -> bool {
        matches!(self, Self::Composition)
    }
}

/// Pure resolver mapping `DF_SCENE_VISUAL_STRATEGY` values to [`SceneVisualStrategy`].
/// Defaults to [`SceneVisualStrategy::Composition`] when unset, blank, or unrecognized.
#[must_use]
pub fn scene_visual_strategy_from_str(raw: Option<&str>) -> SceneVisualStrategy {
    match raw.map(|text| text.trim().to_ascii_lowercase()).as_deref() {
        Some("composition" | "storybook" | "a") => SceneVisualStrategy::Composition,
        Some("full_screen_reference" | "full_screen" | "fullscreen" | "reference" | "b") => {
            SceneVisualStrategy::FullScreenReference
        }
        _ => SceneVisualStrategy::Composition,
    }
}

/// Resolves the active [`SceneVisualStrategy`] from [`SCENE_VISUAL_STRATEGY_VARIABLE`] in the
/// environment (defaulting to [`SceneVisualStrategy::Composition`]).
#[must_use]
pub fn scene_visual_strategy_from_env() -> SceneVisualStrategy {
    scene_visual_strategy_from_str(
        crate::environment::text(SCENE_VISUAL_STRATEGY_VARIABLE).as_deref(),
    )
}

static NEXT_PLATE_ORDINAL: AtomicU64 = AtomicU64::new(1);

/// Active rendered plate metadata and optional SAM3 layout cached for the current session.
#[derive(Debug, Clone)]
pub(super) struct ActivePlate {
    pub(super) location: String,
    pub(super) media: String,
    pub(super) layout: Option<SceneLayout>,
    pub(super) background_cache_key: Option<String>,
}

/// Active `ImageGenerator` job tracked for cancellation when a scene plate is superseded or
/// stopped (`ALPHA-162`).
struct InFlightPlateJob {
    generation: u64,
    job_id: u64,
    generator: Weak<ImageGenerator>,
}

impl InFlightPlateJob {
    fn cancel(self) {
        if let Some(generator) = self.generator.upgrade() {
            generator.cancel(self.job_id);
        }
    }
}

impl fmt::Debug for InFlightPlateJob {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("InFlightPlateJob")
            .field("generation", &self.generation)
            .field("job_id", &self.job_id)
            .finish()
    }
}

/// Shared lifecycle cell for one session's in-flight scene-plate render, background SAM3 scan,
/// monotonic generation counter, completion timestamp, active TV banner label, latest completed
/// plate metadata, renamed NPC SAM3 aliases (`ALPHA-144`, `ALPHA-145`), active TV speech deadline
/// (`ALPHA-166`), and deduplicated background NPC portrait jobs (`ALPHA-113`).
#[derive(Debug, Default)]
pub(super) struct PlateSlot {
    render_task: Mutex<Option<JoinHandle<()>>>,
    in_flight_job: Mutex<Option<InFlightPlateJob>>,
    beat_task: Mutex<Option<JoinHandle<()>>>,
    beat_in_flight_job: Mutex<Option<InFlightPlateJob>>,
    beat_generation: AtomicU64,
    scan_task: Mutex<Option<JoinHandle<()>>>,
    portrait_claimed: Mutex<HashSet<String>>,
    portrait_tasks: Mutex<Vec<JoinHandle<()>>>,
    generation: AtomicU64,
    last_plate_completed_at: Mutex<Option<Instant>>,
    active_tv_speech_until: Mutex<Option<tokio::time::Instant>>,
    active_indicator: Mutex<Option<&'static str>>,
    active_indicator_text: Mutex<Option<String>>,
    in_flight_location: Mutex<Option<String>>,
    in_flight_background_key: Mutex<Option<String>>,
    speaker_aliases: Mutex<BTreeMap<String, Vec<String>>>,
    active: Mutex<Option<ActivePlate>>,
}

impl PlateSlot {
    pub(super) fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Bumps the generation counter and aborts any in-flight plate render (including cancelling
    /// its underlying `ImageGenerator` job via `ALPHA-162`), beat inset task, or SAM3 scan task
    /// without cancelling independent cached NPC portrait jobs.
    fn stop_plate_tasks(&self) {
        let next_generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        self.cancel_in_flight_job_older_than(next_generation);
        self.stop_beat_tasks();
        if let Some(handle) = self
            .render_task
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            handle.abort();
        }
        if let Some(handle) = self
            .scan_task
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            handle.abort();
        }
        *self
            .active_indicator
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        *self
            .active_indicator_text
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        *self
            .in_flight_location
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        *self
            .in_flight_background_key
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        *self
            .last_plate_completed_at
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
    }

    /// Bumps the generation counter and aborts all session-owned plate, SAM3 scan, and NPC
    /// portrait tasks.
    pub(super) fn stop(&self) {
        self.stop_plate_tasks();
        let tasks = std::mem::take(
            &mut *self
                .portrait_tasks
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        for handle in tasks {
            handle.abort();
        }
        self.portrait_claimed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.speaker_aliases
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        *self
            .active_tv_speech_until
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
    }

    /// Records the live deadline until which an actively voiced/displayed speaker bubble on the TV
    /// must be preserved across background scene-plate swaps (`ALPHA-166`).
    pub(super) fn set_active_speech_until(&self, until: Option<tokio::time::Instant>) {
        *self
            .active_tv_speech_until
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = until;
    }

    /// Returns `true` when a live TV speech window is still active (`ALPHA-166`).
    pub(super) fn has_active_speech(&self) -> bool {
        self.active_tv_speech_until
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some_and(|until| until > tokio::time::Instant::now())
    }

    /// Tracks the started `ImageGenerator` job for `generation` so `replace_render_task` or
    /// `stop` can cancel the backend process immediately (`ALPHA-162`). Returns `false` and
    /// immediately cancels `job_id` if `generation` was already superseded.
    fn record_in_flight_job(
        &self,
        generation: u64,
        job_id: u64,
        generator: Weak<ImageGenerator>,
    ) -> bool {
        let mut guard = self
            .in_flight_job
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if self.generation.load(Ordering::SeqCst) != generation {
            drop(guard);
            if let Some(image_generator) = generator.upgrade() {
                image_generator.cancel(job_id);
            }
            return false;
        }
        let earlier = guard.replace(InFlightPlateJob {
            generation,
            job_id,
            generator,
        });
        drop(guard);
        if let Some(earlier) = earlier {
            earlier.cancel();
        }
        true
    }

    /// Clears the tracked `ImageGenerator` job if it still belongs to `generation`.
    fn clear_in_flight_job(&self, generation: u64) {
        let mut guard = self
            .in_flight_job
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if guard
            .as_ref()
            .is_some_and(|job| job.generation == generation)
        {
            *guard = None;
        }
    }

    /// Cancels and clears any tracked `ImageGenerator` job from a generation strictly older than
    /// `min_generation` (`ALPHA-162`).
    fn cancel_in_flight_job_older_than(&self, min_generation: u64) {
        let earlier = {
            let mut guard = self
                .in_flight_job
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if guard
                .as_ref()
                .is_some_and(|job| job.generation < min_generation)
            {
                guard.take()
            } else {
                None
            }
        };
        if let Some(earlier) = earlier {
            earlier.cancel();
        }
    }

    /// Bumps the beat-inset generation and aborts any in-flight beat inset task without touching
    /// the room anchor render task.
    pub(super) fn stop_beat_tasks(&self) {
        let next_beat_gen = self.beat_generation.fetch_add(1, Ordering::SeqCst) + 1;
        self.cancel_beat_job_older_than(next_beat_gen);
        if let Some(handle) = self
            .beat_task
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            handle.abort();
        }
    }

    fn current_beat_generation(&self) -> u64 {
        self.beat_generation.load(Ordering::SeqCst)
    }

    fn record_beat_in_flight_job(
        &self,
        generation: u64,
        job_id: u64,
        generator: Weak<ImageGenerator>,
    ) -> bool {
        let mut guard = self
            .beat_in_flight_job
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if self.beat_generation.load(Ordering::SeqCst) != generation {
            drop(guard);
            if let Some(image_generator) = generator.upgrade() {
                image_generator.cancel(job_id);
            }
            return false;
        }
        let earlier = guard.replace(InFlightPlateJob {
            generation,
            job_id,
            generator,
        });
        drop(guard);
        if let Some(earlier) = earlier {
            earlier.cancel();
        }
        true
    }

    fn clear_beat_in_flight_job(&self, generation: u64) {
        let mut guard = self
            .beat_in_flight_job
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if guard
            .as_ref()
            .is_some_and(|job| job.generation == generation)
        {
            *guard = None;
        }
    }

    fn cancel_beat_job_older_than(&self, min_generation: u64) {
        let earlier = {
            let mut guard = self
                .beat_in_flight_job
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if guard
                .as_ref()
                .is_some_and(|job| job.generation < min_generation)
            {
                guard.take()
            } else {
                None
            }
        };
        if let Some(earlier) = earlier {
            earlier.cancel();
        }
    }

    fn replace_beat_task(&self, generation: u64, handle: JoinHandle<()>) -> bool {
        self.cancel_beat_job_older_than(generation);
        let earlier = self
            .beat_task
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .replace(handle);
        if let Some(earlier) = earlier {
            let was_running = !earlier.is_finished();
            earlier.abort();
            return was_running;
        }
        false
    }

    /// Claims one-shot portrait generation ownership for `slug` in this session (`ALPHA-113`).
    /// Returns `true` only the first time `slug` is claimed so an NPC is never generated twice.
    pub(super) fn claim_npc_portrait(&self, slug: &str) -> bool {
        self.portrait_claimed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(slug.to_ascii_lowercase())
    }

    /// Carries portrait generation claim ownership across an NPC rename (`ALPHA-144`) so an
    /// already-claimed placeholder NPC never spawns a second duplicate portrait job under their
    /// newly revealed name.
    pub(super) fn migrate_npc_portrait_claim(&self, old_name: &str, new_name: &str) {
        let (Some(old_slug), Some(new_slug)) = (
            Speech::npc_voice_slug(old_name),
            Speech::npc_voice_slug(new_name),
        ) else {
            return;
        };
        let mut claimed = self
            .portrait_claimed
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if claimed.contains(&old_slug) {
            claimed.insert(new_slug);
        }
    }

    /// Registers `old_name` (and its canonical slug plus any earlier aliases) as a SAM3 layout
    /// lookup alias for `new_name` so `find_speaker_region(new_name)` immediately anchors onto
    /// the existing plate's region without waiting for a fresh plate scan (`ALPHA-144`,
    /// `ALPHA-145`).
    pub(super) fn register_speaker_alias(&self, old_name: &str, new_name: &str) {
        let old_trimmed = old_name.trim();
        let new_trimmed = new_name.trim();
        let (Some(old_slug), Some(new_slug)) = (
            Speech::npc_voice_slug(old_trimmed),
            Speech::npc_voice_slug(new_trimmed),
        ) else {
            return;
        };
        if old_slug.eq_ignore_ascii_case(&new_slug) {
            return;
        }
        let mut guard = self
            .speaker_aliases
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut inherited = guard.get(&old_slug).cloned().unwrap_or_default();
        if !inherited
            .iter()
            .any(|item| item.eq_ignore_ascii_case(&old_slug))
        {
            inherited.push(old_slug);
        }
        if !inherited
            .iter()
            .any(|item| item.eq_ignore_ascii_case(old_trimmed))
        {
            inherited.push(old_trimmed.to_owned());
        }
        let entry = guard.entry(new_slug.clone()).or_default();
        for alias in inherited {
            if entry.len() >= MAXIMUM_ALIASES_PER_SPEAKER {
                break;
            }
            if !entry.iter().any(|item| item.eq_ignore_ascii_case(&alias)) {
                entry.push(alias);
            }
        }
        while guard.len() > MAXIMUM_SPEAKER_ALIASES {
            let Some(evict) = guard
                .keys()
                .find(|key| key.as_str() != new_slug.as_str())
                .cloned()
            else {
                break;
            };
            guard.remove(&evict);
        }
    }

    fn track_portrait_task(&self, handle: JoinHandle<()>) {
        let mut guard = self
            .portrait_tasks
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        guard.retain(|existing| !existing.is_finished());
        guard.push(handle);
    }

    /// Current generation number.
    pub(super) fn current_generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }

    /// Whether a scene-plate render task is currently running in this slot (`ALPHA-059`).
    pub(super) fn is_render_in_flight(&self) -> bool {
        self.render_task
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .is_some_and(|handle| !handle.is_finished())
    }

    /// Whether a scene-plate render is currently in flight for `location` (`ALPHA-137`).
    pub(super) fn is_rendering_location(&self, location: &str) -> bool {
        if !self.is_render_in_flight() {
            return false;
        }
        let wanted = clean_phrase(location);
        self.in_flight_location
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_deref()
            .is_some_and(|in_flight| clean_phrase(in_flight).eq_ignore_ascii_case(&wanted))
    }

    fn set_in_flight_location(&self, location: String) {
        *self
            .in_flight_location
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(location);
    }

    fn set_in_flight_background_key(&self, key: Option<String>) {
        *self
            .in_flight_background_key
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = key;
    }

    /// Returns the deterministic composition background cache key currently displayed on the TV,
    /// if the active plate was rendered in [`SceneVisualStrategy::Composition`] mode.
    pub(super) fn active_background_key(&self) -> Option<String> {
        self.active
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .and_then(|plate| plate.background_cache_key.clone())
    }

    /// Returns `true` when `cache_key` matches either the currently displayed composition
    /// background plate or an in-flight composition background render.
    pub(super) fn has_background_key_active_or_in_flight(&self, cache_key: &str) -> bool {
        if self
            .active_background_key()
            .as_deref()
            .is_some_and(|active| active == cache_key)
        {
            return true;
        }
        self.is_render_in_flight()
            && self
                .in_flight_background_key
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_deref()
                .is_some_and(|in_flight| in_flight == cache_key)
    }

    /// Returns the active TV banner label (`"Painting the scene..."` or `"Updating the scene..."`)
    /// while a plate render is in flight (`ALPHA-066`).
    pub(super) fn active_indicator(&self) -> Option<&'static str> {
        if !self.is_render_in_flight() {
            return None;
        }
        *self
            .active_indicator
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Returns the exact active TV banner text (e.g. `"Moving to Wayfarer's Rest"` or
    /// `"Updating the scene..."`) while a plate render is in flight (`ALPHA-155`).
    pub(super) fn active_indicator_text(&self) -> Option<String> {
        if !self.is_render_in_flight() {
            return None;
        }
        self.active_indicator_text
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn set_indicator(&self, indicator: &'static str, display_text: String) {
        *self
            .active_indicator
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(indicator);
        *self
            .active_indicator_text
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(display_text);
    }

    fn clear_indicator_if_generation(&self, generation: u64) {
        if self.generation.load(Ordering::SeqCst) == generation {
            *self
                .active_indicator
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = None;
            *self
                .active_indicator_text
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = None;
            *self
                .in_flight_location
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = None;
            *self
                .in_flight_background_key
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = None;
        }
    }

    /// Elapsed duration since the most recent completed scene plate, if any (`ALPHA-059`).
    pub(super) fn elapsed_since_last_plate(&self) -> Option<Duration> {
        self.last_plate_completed_at
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .map(|completed| completed.elapsed())
    }

    /// Returns the active plate media file if it belongs to `location` (for edit continuity).
    pub(super) fn continuity_base_for(&self, location: &str) -> Option<String> {
        let wanted = clean_phrase(location);
        let guard = self.active.lock().unwrap_or_else(PoisonError::into_inner);
        guard.as_ref().and_then(|plate| {
            clean_phrase(&plate.location)
                .eq_ignore_ascii_case(&wanted)
                .then(|| plate.media.clone())
        })
    }

    /// Returns the currently active plate media file, if any.
    pub(super) fn active_media(&self) -> Option<String> {
        let guard = self.active.lock().unwrap_or_else(PoisonError::into_inner);
        guard.as_ref().map(|plate| plate.media.clone())
    }

    /// Returns the location name rendered on the currently active TV plate, if any (`ALPHA-107`).
    pub(super) fn active_location(&self) -> Option<String> {
        let guard = self.active.lock().unwrap_or_else(PoisonError::into_inner);
        guard.as_ref().map(|plate| plate.location.clone())
    }

    /// Seeds the slot with a restored plate and optional SAM3 layout after a session restart
    /// (`ALPHA-058`).
    pub(super) fn seed_restored(
        &self,
        location: String,
        media: String,
        layout: Option<SceneLayout>,
    ) {
        let mut guard = self.active.lock().unwrap_or_else(PoisonError::into_inner);
        *guard = Some(ActivePlate {
            location,
            media,
            layout,
            background_cache_key: None,
        });
        drop(guard);
        *self
            .last_plate_completed_at
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
    }

    /// Records the latest completed plate if `generation` is still current.
    #[cfg(test)]
    pub(super) fn record_ready(&self, generation: u64, location: String, media: String) -> bool {
        self.record_ready_with_key(generation, location, media, None)
    }

    /// Records the latest completed plate and optional composition background cache key if
    /// `generation` is still current.
    pub(super) fn record_ready_with_key(
        &self,
        generation: u64,
        location: String,
        media: String,
        background_cache_key: Option<String>,
    ) -> bool {
        if self.generation.load(Ordering::SeqCst) != generation {
            return false;
        }
        let mut guard = self.active.lock().unwrap_or_else(PoisonError::into_inner);
        *guard = Some(ActivePlate {
            location,
            media,
            layout: None,
            background_cache_key,
        });
        drop(guard);
        *self
            .last_plate_completed_at
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
        true
    }

    /// Attaches a scanned SAM3 `SceneLayout` to the active plate if `generation` is still current.
    pub(super) fn set_layout(&self, generation: u64, layout: SceneLayout) -> bool {
        if self.generation.load(Ordering::SeqCst) != generation {
            return false;
        }
        let mut guard = self.active.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(plate) = guard.as_mut() {
            plate.layout = Some(layout);
            return true;
        }
        false
    }

    /// Replaces the tracked render handle, aborting any earlier in-flight task and cancelling its
    /// underlying `ImageGenerator` job (`ALPHA-162`). Returns `true` when an unfinished prior task
    /// was aborted.
    fn replace_render_task(&self, generation: u64, handle: JoinHandle<()>) -> bool {
        self.cancel_in_flight_job_older_than(generation);
        let earlier = self
            .render_task
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .replace(handle);
        if let Some(earlier) = earlier {
            let was_running = !earlier.is_finished();
            earlier.abort();
            return was_running;
        }
        false
    }

    /// Replaces the tracked SAM3 scan handle, aborting any earlier in-flight scan.
    fn replace_scan_task(&self, handle: JoinHandle<()>) {
        let earlier = self
            .scan_task
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .replace(handle);
        if let Some(earlier) = earlier {
            earlier.abort();
        }
    }

    /// Looks up a matching character region in the active plate's cached SAM3 layout by normalized
    /// id slug, exact display name, unambiguous first-name match (`ALPHA-057`), or any registered
    /// rename alias (`ALPHA-144`, `ALPHA-145`). Returns `(matched_label, other_labels, media)`.
    pub(super) fn find_speaker_region(
        &self,
        speaker_name: &str,
    ) -> Option<(String, Vec<String>, String)> {
        let aliases: Vec<String> = Speech::npc_voice_slug(speaker_name)
            .and_then(|slug| {
                self.speaker_aliases
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .get(&slug)
                    .cloned()
            })
            .unwrap_or_default();
        let guard = self.active.lock().unwrap_or_else(PoisonError::into_inner);
        let plate = guard.as_ref()?;
        let layout = plate.layout.as_ref()?;
        let matched = match_speaker_in_layout(layout, speaker_name).or_else(|| {
            aliases
                .iter()
                .find_map(|alias| match_speaker_in_layout(layout, alias))
        })?;
        let others: Vec<String> = layout
            .names()
            .into_iter()
            .filter(|name| *name != matched)
            .map(str::to_owned)
            .collect();
        Some((matched, others, plate.media.clone()))
    }
}

/// Looks up `speaker_name` in the live TV backdrop's active [`SceneLayout`] (such as the synthetic
/// `"storybook-sam"` layout built from staged cutout figures when using composition plates).
pub(super) fn find_speaker_in_backdrop(
    app: &AppState,
    speaker_name: &str,
) -> Option<(String, Vec<String>, String)> {
    let backdrop = app.playground().scene_backdrop();
    let image = backdrop.set_value()?;
    let layout = image.layout.as_ref()?;
    let matched = match_speaker_in_layout(layout, speaker_name)?;
    let others: Vec<String> = layout
        .names()
        .into_iter()
        .filter(|name| *name != matched)
        .map(str::to_owned)
        .collect();
    Some((matched, others, image.media.clone()))
}

/// Looks up `speaker_name` in `layout` by normalized id slug, exact display name, or unambiguous
/// first-name match (`ALPHA-057`, `ALPHA-094`).
fn match_speaker_in_layout(layout: &SceneLayout, speaker_name: &str) -> Option<String> {
    let trimmed = speaker_name.trim();
    if trimmed.is_empty() {
        return None;
    }
    let slug = Speech::npc_voice_slug(trimmed);
    layout
        .regions()
        .iter()
        .find_map(|region| {
            let label = region.label()?;
            let exact_label = label.eq_ignore_ascii_case(trimmed)
                || slug
                    .as_deref()
                    .is_some_and(|candidate| label.eq_ignore_ascii_case(candidate));
            let exact_display = region.display_name().is_some_and(|display| {
                let clean_display = display.trim();
                clean_display.eq_ignore_ascii_case(trimmed)
                    || slug.as_deref().is_some_and(|candidate| {
                        Speech::npc_voice_slug(clean_display)
                            .as_deref()
                            .is_some_and(|disp_slug| disp_slug.eq_ignore_ascii_case(candidate))
                    })
            });
            (exact_label || exact_display).then(|| label.to_owned())
        })
        .or_else(|| {
            let wanted_first = first_name_token(trimmed)?;
            let mut first_matches = layout.regions().iter().filter_map(|region| {
                let label = region.label()?;
                let label_first = first_name_token(label);
                let display_first = region.display_name().and_then(first_name_token);
                let matches = label_first
                    .is_some_and(|token| token.eq_ignore_ascii_case(wanted_first))
                    || display_first.is_some_and(|token| token.eq_ignore_ascii_case(wanted_first));
                matches.then(|| label.to_owned())
            });
            let first = first_matches.next()?;
            first_matches.next().is_none().then_some(first)
        })
}

/// Returns `true` when every non-empty NPC name in `present_npcs` is already anchored in `layout`
/// (`ALPHA-094`). Returns `true` when `present_npcs` is empty; returns `false` when any present
/// NPC is missing or `layout` is absent while NPCs are present.
pub(super) fn layout_covers_npcs(layout: Option<&SceneLayout>, present_npcs: &[String]) -> bool {
    let required: Vec<&str> = present_npcs
        .iter()
        .map(String::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .collect();
    if required.is_empty() {
        return true;
    }
    let Some(layout) = layout else {
        return false;
    };
    required
        .iter()
        .all(|name| match_speaker_in_layout(layout, name).is_some())
}

/// Checks whether a cached plate file exists on disk and its stored SAM3 `<media>.layout.json`
/// already covers every currently present NPC (`ALPHA-094`).
pub(super) async fn cached_plate_covers_npcs(
    app: &AppState,
    media: &str,
    present_npcs: &[String],
) -> bool {
    let files = app.playground().files();
    let media_dir = media_directory(files);
    if !is_existing_media_picture(&media_dir, media)
        || crate::world::atlas::is_legacy_colliding_plate_name(media)
    {
        return false;
    }
    if present_npcs.iter().all(|name| name.trim().is_empty()) {
        return true;
    }
    let layouts_dir = files.assets().join(LAYOUT_DIRECTORY);
    let media_for_task = media.to_owned();
    let layout = tokio::task::spawn_blocking(move || {
        crate::seat::live_state::load_plate_layout(&media_dir, &layouts_dir, &media_for_task)
    })
    .await
    .ok()
    .flatten();
    layout_covers_npcs(layout.as_ref(), present_npcs)
}

fn first_name_token(raw: &str) -> Option<&str> {
    let token = raw
        .trim()
        .split(|ch: char| ch.is_whitespace() || ch == '_' || ch == '-')
        .find(|part| !part.is_empty())?
        .trim_matches(|ch: char| !ch.is_ascii_alphanumeric());
    (token.len() >= 2).then_some(token)
}

/// Visual-only summary of one seated hero included in a scene-plate prompt and reference list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SeatedHeroVisual {
    pub(super) seat: Option<u64>,
    pub(super) persona_id: String,
    pub(super) display_name: String,
    pub(super) species: String,
    pub(super) class: String,
    pub(super) description: String,
    pub(super) reference_picture: Option<String>,
    pub(super) visual_condition: Option<String>,
}

/// Attaches active per-seat hero physical conditions (`ALPHA-141`) onto `heroes` before building a
/// scene-plate prompt.
pub(super) fn attach_hero_visual_conditions(
    heroes: &mut [SeatedHeroVisual],
    conditions: &BTreeMap<u64, String>,
) {
    for hero in heroes {
        hero.visual_condition = hero
            .seat
            .and_then(|seat| conditions.get(&seat))
            .map(|cond| cond.trim())
            .filter(|cond| !cond.is_empty())
            .map(str::to_owned);
    }
}

/// Builds the descriptive TV status pill shown while transitioning to a new location (`ALPHA-155`).
/// Falls back to `"Moving to new location"` when `location` is empty.
pub(super) fn moving_to_scene_title(location: &str) -> String {
    let clean = clean_phrase(location);
    if clean.is_empty() {
        "Moving to new location".to_owned()
    } else {
        format!("Moving to {clean}")
    }
}

/// Native OpenAI/Codex landscape aspect (`1536x1024` -> `3:2`) so delivered plates never distort.
pub(super) fn native_plate_aspect() -> Aspect {
    PictureSize::new(NATIVE_LANDSCAPE_WIDTH_PX, NATIVE_LANDSCAPE_HEIGHT_PX)
        .ok()
        .and_then(Aspect::of_size)
        .unwrap_or(Aspect::WIDE)
}

/// Square `1:1` framing used for fast living-storyboard beat inset panels.
pub(super) fn square_inset_aspect() -> Aspect {
    Aspect::new(1, 1).unwrap_or(Aspect::PORTRAIT)
}

/// Returns `true` when `camera_shot` is an intimate, detail, two-shot, or heroic action beat
/// suited for a fast `1:1` storyboard inset panel rather than replacing the whole room anchor.
pub(super) const fn is_beat_inset_shot(camera_shot: CameraShot) -> bool {
    matches!(
        camera_shot,
        CameraShot::TightDramatic
            | CameraShot::DetailInsert
            | CameraShot::TwoShot
            | CameraShot::LowAngleHeroic
    )
}

/// Pure decision helper: whether a turn should render a fast `1:1` living-storyboard Beat Inset
/// panel instead of re-rendering the entire `3:2` room anchor plate.
///
/// Always returns `false` in [`VisualDisplayMode::FullFrame`] (preserving full-frame display
/// plates with zero behavior change) and whenever the party enters a new room or has no anchor
/// plate yet.
pub(super) const fn should_render_beat_inset(
    mode: VisualDisplayMode,
    location_changed: bool,
    has_room_anchor: bool,
    camera_shot: CameraShot,
    model_requested: bool,
) -> bool {
    mode.is_collage()
        && !location_changed
        && has_room_anchor
        && (is_beat_inset_shot(camera_shot) || model_requested)
}

/// Pure decision helper wrapping [`should_render_clock_plate`] with visual display mode awareness:
/// skips 60s background clock room re-renders whenever a collage mode is active so the room anchor
/// stays rock-solid and background image spend drops sharply.
pub(super) fn should_render_clock_plate_for_mode(
    mode: VisualDisplayMode,
    policy: ScenePlatePolicy,
    elapsed_since_last_plate: Option<Duration>,
    idle_since_last_activity: Duration,
    render_in_flight: bool,
    has_seated_players: bool,
) -> bool {
    if mode.is_collage() {
        return false;
    }
    should_render_clock_plate(
        policy,
        elapsed_since_last_plate,
        idle_since_last_activity,
        render_in_flight,
        has_seated_players,
    )
}

/// Runtime scene-plate policy loaded from environment variables on each turn so restarting a
/// container with updated env vars immediately changes cadence, cooldown, interval, or SAM3
/// behavior.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ScenePlatePolicy {
    pub(super) cooldown_turns: u64,
    pub(super) cadence_turns: u64,
    pub(super) interval_secs: u64,
    pub(super) idle_cutoff_secs: u64,
    pub(super) sam3_enabled: bool,
}

impl Default for ScenePlatePolicy {
    fn default() -> Self {
        Self {
            cooldown_turns: DEFAULT_SCENE_PLATE_COOLDOWN_TURNS,
            cadence_turns: DEFAULT_SCENE_PLATE_CADENCE_TURNS,
            interval_secs: DEFAULT_SCENE_PLATE_INTERVAL_SECS,
            idle_cutoff_secs: DEFAULT_SCENE_PLATE_IDLE_CUTOFF_SECS,
            sam3_enabled: true,
        }
    }
}

impl ScenePlatePolicy {
    pub(super) fn from_environment() -> Self {
        let cooldown_turns = crate::environment::text(SCENE_PLATE_COOLDOWN_TURNS_ENV)
            .and_then(|raw| raw.parse::<u64>().ok())
            .unwrap_or(DEFAULT_SCENE_PLATE_COOLDOWN_TURNS);
        let cadence_turns = crate::environment::text(SCENE_PLATE_CADENCE_TURNS_ENV)
            .and_then(|raw| raw.parse::<u64>().ok())
            .unwrap_or(DEFAULT_SCENE_PLATE_CADENCE_TURNS);
        let interval_secs = crate::environment::text(SCENE_PLATE_INTERVAL_SECS_ENV)
            .and_then(|raw| raw.parse::<u64>().ok())
            .unwrap_or(DEFAULT_SCENE_PLATE_INTERVAL_SECS);
        let idle_cutoff_secs = crate::environment::text(SCENE_PLATE_IDLE_CUTOFF_SECS_ENV)
            .and_then(|raw| raw.parse::<u64>().ok())
            .unwrap_or(DEFAULT_SCENE_PLATE_IDLE_CUTOFF_SECS);
        let sam3_enabled = parse_bool_env(
            crate::environment::text(SCENE_SAM3_ENABLED_ENV).as_deref(),
            true,
        );
        Self {
            cooldown_turns,
            cadence_turns,
            interval_secs,
            idle_cutoff_secs,
            sam3_enabled,
        }
    }
}

/// Pure decision helper for the real wall-clock scene-plate refresh timer (`ALPHA-067`):
/// triggers when `interval_secs > 0`, no plate render is currently in flight, at least one player
/// is seated, table activity is within `idle_cutoff_secs` (unless `idle_cutoff_secs == 0`), and
/// `elapsed_since_last_plate >= interval_secs`.
pub(super) fn should_render_clock_plate(
    policy: ScenePlatePolicy,
    elapsed_since_last_plate: Option<Duration>,
    idle_since_last_activity: Duration,
    render_in_flight: bool,
    has_seated_players: bool,
) -> bool {
    if policy.interval_secs == 0 || render_in_flight || !has_seated_players {
        return false;
    }
    if policy.idle_cutoff_secs > 0
        && idle_since_last_activity >= Duration::from_secs(policy.idle_cutoff_secs)
    {
        return false;
    }
    elapsed_since_last_plate
        .is_some_and(|elapsed| elapsed >= Duration::from_secs(policy.interval_secs))
}

pub(super) fn parse_bool_env(raw: Option<&str>, default: bool) -> bool {
    match raw.map(|text| text.trim().to_ascii_lowercase()).as_deref() {
        Some("1" | "true" | "yes" | "on") => true,
        Some("0" | "false" | "no" | "off") => false,
        _ => default,
    }
}

/// Pure decision helper determining whether a gameplay turn should trigger a new scene plate
/// (`ALPHA-043`, `ALPHA-045`, `ALPHA-059`):
/// - Always renders when `location_changed` is true (superseding any in-flight render).
/// - Never overlaps an in-flight render for a same-location periodic or interval refresh.
/// - Triggers a time-based refresh when `interval_secs > 0`, `!render_in_flight`, and
///   `elapsed_since_last_plate >= Duration::from_secs(interval_secs)`.
/// - Otherwise enforces `cooldown_turns` when staying in the same location, then renders on
///   `model_requested` or `cadence_turns > 0 && turns_since_last_plate >= cadence_turns`.
pub(super) fn should_render_plate_with_elapsed(
    policy: ScenePlatePolicy,
    location_changed: bool,
    model_requested: bool,
    turns_since_last_plate: u64,
    elapsed_since_last_plate: Option<Duration>,
    render_in_flight: bool,
) -> bool {
    if location_changed {
        return true;
    }
    if render_in_flight {
        return false;
    }
    let interval_due = policy.interval_secs > 0
        && elapsed_since_last_plate
            .is_some_and(|elapsed| elapsed >= Duration::from_secs(policy.interval_secs));
    if interval_due {
        return true;
    }
    if turns_since_last_plate <= policy.cooldown_turns {
        return false;
    }
    model_requested || (policy.cadence_turns > 0 && turns_since_last_plate >= policy.cadence_turns)
}

/// Evaluates [`should_render_plate_with_elapsed`] with no elapsed-interval trigger and no
/// in-flight render.
#[cfg(test)]
pub(super) fn should_render_turn_plate_with(
    policy: ScenePlatePolicy,
    location_changed: bool,
    model_requested: bool,
    turns_since_last_plate: u64,
) -> bool {
    should_render_plate_with_elapsed(
        policy,
        location_changed,
        model_requested,
        turns_since_last_plate,
        None,
        false,
    )
}

/// Evaluates [`should_render_turn_plate_with`] against the current environment's policy.
#[cfg(test)]
pub(super) fn should_render_turn_plate(
    location_changed: bool,
    model_requested: bool,
    turns_since_last_plate: u64,
) -> bool {
    should_render_turn_plate_with(
        ScenePlatePolicy::from_environment(),
        location_changed,
        model_requested,
        turns_since_last_plate,
    )
}

/// Evaluates [`should_render_plate_with_elapsed`] against the current environment's policy and
/// live [`PlateSlot`] timing/in-flight state (`ALPHA-059`).
pub(super) fn should_render_turn_plate_for_slot(
    plate_slot: &PlateSlot,
    location_changed: bool,
    model_requested: bool,
    turns_since_last_plate: u64,
) -> bool {
    should_render_plate_with_elapsed(
        ScenePlatePolicy::from_environment(),
        location_changed,
        model_requested,
        turns_since_last_plate,
        plate_slot.elapsed_since_last_plate(),
        plate_slot.is_render_in_flight(),
    )
}

/// Collects visual summaries and reference pictures (`ref-*.png` preferred, `portrait-*.png`
/// fallback) for all currently seated heroes using `studio.json` (`LookStudio::locked_look`).
pub(super) async fn collect_seated_hero_visuals(app: &AppState) -> Vec<SeatedHeroVisual> {
    let records = {
        let Ok(mut open) = app.seats().open().await else {
            return Vec::new();
        };
        let books = open.books();
        let mut seated = books.records().to_vec();
        seated.sort_by_key(|record| record.seat);
        let mut heroes = Vec::new();
        for record in seated {
            let Some(hero_id) = record.hero else {
                continue;
            };
            let Some(hero) = books.hero(hero_id).cloned() else {
                continue;
            };
            let persona = record
                .persona
                .clone()
                .unwrap_or_else(|| crate::creation::rules::sheet_id(hero_id));
            heroes.push((record.seat, persona, hero));
        }
        heroes
    };

    let media_dir = media_directory(app.playground().files());
    let mut visuals = Vec::with_capacity(records.len());
    for (seat, persona_id, hero) in records {
        let locked_look = LookStudio::locked_look(app, &hero)
            .await
            .ok()
            .flatten()
            .filter(|look| !look.trim().is_empty());
        let description = locked_look.unwrap_or_else(|| {
            let details: Vec<String> = hero
                .look
                .as_ref()
                .map(|look| {
                    look.details
                        .iter()
                        .take(4)
                        .map(|detail| detail.what.clone())
                        .collect()
                })
                .unwrap_or_default();
            if details.is_empty() {
                format!("a {} {} adventurer", hero.species.trim(), hero.class.trim())
            } else {
                format!(
                    "a {} {} adventurer ({})",
                    hero.species.trim(),
                    hero.class.trim(),
                    details.join(", ")
                )
            }
        });

        let sheet_ref = LookStudio::reference_of(app, &persona_id)
            .await
            .ok()
            .flatten();
        let candidates = [
            sheet_ref.as_deref(),
            hero.pack.sheet.picture(),
            hero.portrait.as_deref(),
            hero.pack.portrait.picture(),
            hero.pack.headshot.picture(),
        ];
        let reference_picture = candidates
            .into_iter()
            .flatten()
            .find(|picture| is_existing_media_picture(&media_dir, picture))
            .map(str::to_owned);

        visuals.push(SeatedHeroVisual {
            seat: Some(seat),
            persona_id,
            display_name: hero.name,
            species: hero.species,
            class: hero.class,
            description,
            reference_picture,
            visual_condition: None,
        });
    }
    visuals
}

fn is_existing_media_picture(media_dir: &Path, picture: &str) -> bool {
    check_picture_name(picture).is_ok() && media_dir.join(picture).is_file()
}

/// Closed cinematographic camera lens and shot-framing vocabulary (`ALPHA-071`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum CameraShot {
    #[default]
    EstablishingWide,
    MediumEnsemble,
    TwoShot,
    TightDramatic,
    LowAngleHeroic,
    DetailInsert,
}

impl CameraShot {
    pub(super) const ALL: [Self; 6] = [
        Self::EstablishingWide,
        Self::MediumEnsemble,
        Self::TwoShot,
        Self::TightDramatic,
        Self::LowAngleHeroic,
        Self::DetailInsert,
    ];

    pub(super) const fn key(self) -> &'static str {
        match self {
            Self::EstablishingWide => "establishing_wide",
            Self::MediumEnsemble => "medium_ensemble",
            Self::TwoShot => "two_shot",
            Self::TightDramatic => "tight_dramatic",
            Self::LowAngleHeroic => "low_angle_heroic",
            Self::DetailInsert => "detail_insert",
        }
    }

    pub(super) fn from_key(key: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|variant| variant.key() == key.trim())
    }

    pub(super) const fn lens_spec(self) -> &'static str {
        match self {
            Self::EstablishingWide => {
                "24mm wide-angle lens at f/5.6, deep focus establishing shot showing the full \
                 room architecture, exits, and every figure's spatial placement"
            }
            Self::MediumEnsemble => {
                "35mm lens at f/4, candid medium-wide ensemble frame capturing multiple \
                 characters reacting and moving naturally through the space"
            }
            Self::TwoShot => {
                "50mm lens at f/2.8, natural shallow depth-of-field over-the-shoulder two-shot \
                 framing an active exchange between characters in their current staged posture \
                 without inventing a table or seating standing characters"
            }
            Self::TightDramatic => {
                "85mm telephoto lens at f/2.0, tight dramatic medium close-up with creamy \
                 background falloff and sharp skin/eye detail for intense intra-character \
                 dialogue or confrontation"
            }
            Self::LowAngleHeroic => {
                "28mm lens at f/4, subtle low-angle cinematic still heightening tension, looming \
                 architecture, or sudden dramatic turns"
            }
            Self::DetailInsert => {
                "50mm lens at f/2.8, close mid-ground character-and-action framing centered on \
                 hands, props, and faces around a focal object while keeping speakers visible in \
                 their current staged posture without inventing a table or seating standing \
                 characters"
            }
        }
    }
}

/// Deterministically selects the next wall-clock refresh camera shot so every `kind="clock"`
/// plate refresh uses a distinct lens and angle from `last` (`ALPHA-071`).
pub(super) fn next_clock_camera_shot(last: Option<CameraShot>, has_npcs: bool) -> CameraShot {
    const WITH_NPCS: [CameraShot; 4] = [
        CameraShot::MediumEnsemble,
        CameraShot::TwoShot,
        CameraShot::EstablishingWide,
        CameraShot::LowAngleHeroic,
    ];
    const WITHOUT_NPCS: [CameraShot; 3] = [
        CameraShot::MediumEnsemble,
        CameraShot::EstablishingWide,
        CameraShot::LowAngleHeroic,
    ];
    let cycle: &[CameraShot] = if has_npcs { &WITH_NPCS } else { &WITHOUT_NPCS };
    match last.and_then(|prev| cycle.iter().position(|shot| *shot == prev)) {
        Some(index) => cycle[(index + 1) % cycle.len()],
        None => cycle[0],
    }
}

/// Continuity policy for selecting an edit base plate (`ALPHA-068`, `ALPHA-091`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ContinuityMode {
    /// Prefer the room's clean first `anchor_media` to prevent painterly compounding.
    PreferAnchor,
    /// Edit from the latest plate (e.g. a physical state change without full action break).
    PreferLatest,
    /// Render fresh (`None` base) from the locked `RoomBlueprint` and hero reference sheets so
    /// characters physically move into combat or dramatic action (`ALPHA-091`).
    FreshAction,
}

/// Selects the continuity policy for a 60s wall-clock plate refresh (`ALPHA-147`): when the
/// current room has accumulated persistent `state_changes`, active `occupants`, visible scene
/// NPCs, or active physical wear conditions, evolve forward from the latest plate
/// (`ContinuityMode::PreferLatest`) instead of rewinding to an earlier `anchor_media`.
pub(super) fn clock_refresh_continuity_mode(
    room_state: Option<&RoomState>,
    has_scene_npcs: bool,
    has_visual_conditions: bool,
) -> ContinuityMode {
    let room_evolved =
        room_state.is_some_and(|rs| !rs.state_changes.is_empty() || !rs.occupants.is_empty());
    if room_evolved || has_scene_npcs || has_visual_conditions {
        ContinuityMode::PreferLatest
    } else {
        ContinuityMode::PreferAnchor
    }
}

/// Returns `true` when combat erupts (`MusicMood::CombatStart`) or dramatic physical action
/// changes the room during danger/tension with a wide or heroic camera shift (`ALPHA-091`),
/// allowing a fresh plate render (`None` base) while preserving the locked `RoomBlueprint` and
/// hero reference sheets.
pub(super) fn should_break_continuity_for_action(
    mood: MusicMood,
    camera_shot: CameraShot,
    dramatic_state_change: bool,
) -> bool {
    if mood == MusicMood::CombatStart {
        return true;
    }
    dramatic_state_change
        && matches!(mood, MusicMood::Danger | MusicMood::Tension)
        && matches!(
            camera_shot,
            CameraShot::LowAngleHeroic | CameraShot::EstablishingWide
        )
}

/// Resolves the continuity base image for a same-location or dirty-revisit refresh:
/// - Returns `None` under [`ContinuityMode::FreshAction`] so dynamic fight plates are never
///   locked onto a static doorway standing base (`ALPHA-091`).
/// - Prefers the room's first clean non-edited `anchor_media` under
///   [`ContinuityMode::PreferAnchor`] so chained edits never compound into painterly smoothing
///   (`ALPHA-068`).
pub(super) fn choose_continuity_base(
    app: &AppState,
    plate_slot: &PlateSlot,
    place_id: &str,
    location: &str,
    cached_plate: Option<&CachedPlate>,
    location_changed: bool,
    mode: ContinuityMode,
) -> Option<String> {
    if mode == ContinuityMode::FreshAction {
        return None;
    }
    let media_dir = media_directory(app.playground().files());
    let safe_for_place = |candidate: &str| {
        if !is_existing_media_picture(&media_dir, candidate) {
            return false;
        }
        if crate::world::atlas::plate_media_matches_place(candidate, place_id) {
            true
        } else {
            app.record_line(format!(
                "NARRATIVE plate_base_rejected place_id={place_id} media={candidate}"
            ));
            false
        }
    };
    if mode == ContinuityMode::PreferAnchor
        && let Some(anchor) = cached_plate
            .and_then(|plate| plate.anchor_media.as_deref())
            .filter(|candidate| safe_for_place(candidate))
    {
        return Some(anchor.to_owned());
    }
    if !location_changed
        && let Some(slot_media) = plate_slot
            .continuity_base_for(location)
            .filter(|candidate| safe_for_place(candidate))
    {
        return Some(slot_media);
    }
    cached_plate
        .map(|plate| plate.media.as_str())
        .filter(|candidate| safe_for_place(candidate))
        .map(str::to_owned)
}

/// Concise anti-grid guardrail folded into `house_closing` whenever a composite Cast Reference
/// Contact Sheet is attached (`ALPHA-134` Phase 3).
const CAST_SHEET_CLOSING_GUARD: &str = concat!(
    "Render ONE single continuous live-action frame using each cast-sheet tile solely for face, ",
    "hair, build, age, and clothing—never a grid, collage, panel border, or split-screen."
);

/// Builds an opening scene-plate prompt using DungeonFlux's house photography style
/// (`BriefStyle::default()`), omitting hero proper names so no names appear on signboards.
#[cfg(test)]
pub(super) fn build_opening_plate_prompt(
    location: &str,
    atmosphere: &str,
    heroes: &[SeatedHeroVisual],
) -> String {
    build_opening_plate_prompt_with_clock(location, atmosphere, heroes, None)
}

/// Builds an opening scene-plate prompt enriched with authoritative [`WorldClock`] lighting and
/// budgeted via [`PromptBudgetConfig`] (`ALPHA-134`, `ALPHA-156`).
pub(super) fn build_opening_plate_prompt_with_clock(
    location: &str,
    atmosphere: &str,
    heroes: &[SeatedHeroVisual],
    world_clock: Option<&WorldClock>,
) -> String {
    let style = BriefStyle::default();
    let place = location.trim();
    let mood = atmosphere.trim();
    let mut camera_style = format!(
        "Camera & framing: {}. {} {place}.",
        CameraShot::EstablishingWide.lens_spec(),
        style.direction
    );
    if let Some(clock) = world_clock {
        camera_style.push(' ');
        camera_style.push_str(&clock.plate_time_weather_line());
    }
    let cast_manifest = format_heroes_manifest(heroes, None, MAXIMUM_HERO_INLINE_CHARS);
    let house_closing = format_house_closing(&style, false);
    let sections = ScenePromptSections {
        camera_style,
        action_staging: mood.to_owned(),
        cast_manifest,
        room_geometry: String::new(),
        state_changes: String::new(),
        house_closing,
    };
    let config = build_budget_config(&sections);
    compose_scene_prompt(&sections, &config).text
}

/// Builds an in-play turn scene-plate prompt using DungeonFlux's house style and requested
/// [`CameraShot`]. When `editing_base` is true, instructs the model to re-frame the exact same
/// room from a fresh camera angle for visual continuity without static duplication.
#[cfg(test)]
pub(super) fn build_turn_plate_prompt(
    location: &str,
    visual_prompt: &str,
    heroes: &[SeatedHeroVisual],
    editing_base: bool,
    camera_shot: CameraShot,
) -> String {
    build_turn_plate_prompt_with_conditions(
        location,
        visual_prompt,
        heroes,
        &[],
        &BTreeMap::new(),
        editing_base,
        camera_shot,
    )
}

/// Builds an in-play turn scene-plate prompt while also injecting active NPC `visual_condition`
/// wear clauses for unblueprinted rooms (`ALPHA-141`).
#[cfg(test)]
pub(super) fn build_turn_plate_prompt_with_conditions(
    location: &str,
    visual_prompt: &str,
    heroes: &[SeatedHeroVisual],
    scene_npcs: &[SceneNpc],
    npc_conditions: &BTreeMap<String, String>,
    editing_base: bool,
    camera_shot: CameraShot,
) -> String {
    build_turn_plate_prompt_with_context(TurnPlatePromptInput {
        location,
        visual_prompt,
        heroes,
        scene_npcs,
        npc_conditions,
        editing_base,
        camera_shot,
        world_clock: None,
        cast_sheet_tags: None,
    })
}

/// Full structured inputs for [`build_turn_plate_prompt_with_context`] (`ALPHA-134`, `ALPHA-156`).
pub(super) struct TurnPlatePromptInput<'a> {
    pub(super) location: &'a str,
    pub(super) visual_prompt: &'a str,
    pub(super) heroes: &'a [SeatedHeroVisual],
    pub(super) scene_npcs: &'a [SceneNpc],
    pub(super) npc_conditions: &'a BTreeMap<String, String>,
    pub(super) editing_base: bool,
    pub(super) camera_shot: CameraShot,
    pub(super) world_clock: Option<&'a WorldClock>,
    pub(super) cast_sheet_tags: Option<&'a BTreeMap<String, String>>,
}

/// Builds a budgeted turn scene-plate prompt with [`WorldClock`] lighting, cast-sheet tags,
/// active NPC/hero visual conditions, and guaranteed section floors (`ALPHA-134`, `ALPHA-156`).
pub(super) fn build_turn_plate_prompt_with_context(input: TurnPlatePromptInput<'_>) -> String {
    let TurnPlatePromptInput {
        location,
        visual_prompt,
        heroes,
        scene_npcs,
        npc_conditions,
        editing_base,
        camera_shot,
        world_clock,
        cast_sheet_tags,
    } = input;
    let style = BriefStyle::default();
    let place = location.trim();
    let detail = truncate_at_word_boundary(visual_prompt.trim(), MAXIMUM_VISUAL_BEAT_CHARS);
    let mut camera_style = if editing_base {
        format!(
            "Re-frame this exact same room, lighting, architecture, and people from a fresh \
             camera angle using: {}. Edit this picture of {place} to show the next beat while \
             keeping the same room, architecture, lighting, and people consistent. {} {place}.",
            camera_shot.lens_spec(),
            style.direction
        )
    } else {
        format!(
            "Camera & framing: {}. {} {place}.",
            camera_shot.lens_spec(),
            style.direction
        )
    };
    if let Some(clock) = world_clock {
        camera_style.push(' ');
        camera_style.push_str(&clock.plate_time_weather_line());
    }

    let action_staging = if detail.is_empty() {
        String::new()
    } else if detail.ends_with('.') {
        format!("Current action: {detail}")
    } else {
        format!("Current action: {detail}.")
    };

    let mut cast_parts = Vec::new();
    let mut has_npc_condition = false;
    let visible_npcs: Vec<String> = scene_npcs
        .iter()
        .filter_map(|npc| {
            let condition = npc_condition_for(&npc.name, npc_conditions);
            let tag = cast_tag_for_npc(&npc.name, cast_sheet_tags);
            let has_look = !npc.look.trim().is_empty();
            if condition.is_none() && tag.is_none() && !has_look {
                return None;
            }
            let raw_look = npc_look_with_profile(
                &npc.look,
                Some(npc.voice_gender.key()),
                Some(npc.voice_age.key()),
            );
            let look = truncate_at_word_boundary(&raw_look, MAXIMUM_HERO_INLINE_CHARS);
            let prefix = tag.map_or_else(String::new, |t| format!("{t} "));
            match condition {
                Some(cond) => {
                    has_npc_condition = true;
                    Some(format!(
                        "{prefix}{look} — CURRENT PHYSICAL CONDITION visibly rendered on top of \
                         their locked reference face and clothing: {cond}"
                    ))
                }
                None => Some(format!("{prefix}{look}")),
            }
        })
        .collect();
    if !visible_npcs.is_empty() {
        let heading = if has_npc_condition {
            "Visible NPCs and physical conditions"
        } else {
            "Visible NPCs"
        };
        cast_parts.push(format!("{heading}: {}.", visible_npcs.join("; ")));
    }
    let hero_cap = per_character_budget_chars(1_200, 64, heroes.len().clamp(1, 6))
        .clamp(60, MAXIMUM_HERO_INLINE_CHARS);
    let heroes_line = format_heroes_manifest(heroes, cast_sheet_tags, hero_cap);
    if !heroes_line.is_empty() {
        cast_parts.push(heroes_line);
    }

    let has_cast_sheet = cast_sheet_tags.is_some_and(|tags| !tags.is_empty());
    let sections = ScenePromptSections {
        camera_style,
        action_staging,
        cast_manifest: cast_parts.join(" "),
        room_geometry: String::new(),
        state_changes: String::new(),
        house_closing: format_house_closing(&style, has_cast_sheet),
    };
    let config = build_budget_config(&sections);
    compose_scene_prompt(&sections, &config).text
}

fn npc_condition_for(npc_name: &str, npc_conditions: &BTreeMap<String, String>) -> Option<String> {
    let slug = Speech::npc_voice_slug(npc_name)?;
    let raw = npc_conditions.get(&slug)?.trim();
    if raw.is_empty() {
        return None;
    }
    Some(truncate_chars(raw, MAXIMUM_VISUAL_CONDITION_CHARS))
}

/// Prefixes an NPC's visual description with an explicit gender and age presentation derived
/// strictly from closed `voice_gender` and `voice_age` keys (`ALPHA-085`, `ALPHA-124`).
pub(super) fn npc_look_with_profile(
    look: &str,
    voice_gender: Option<&str>,
    voice_age: Option<&str>,
) -> String {
    let trimmed = look.trim();
    let gender = voice_gender.map(|g| g.trim().to_ascii_lowercase());
    let age = voice_age.map(|a| a.trim().to_ascii_lowercase());
    let label = match (gender.as_deref(), age.as_deref()) {
        (Some("female"), Some("child")) => Some("young girl"),
        (Some("male"), Some("child")) => Some("young boy"),
        (_, Some("child")) => Some("young child"),
        (Some("female"), Some("elder")) => Some("elderly woman"),
        (Some("male"), Some("elder")) => Some("elderly man"),
        (_, Some("elder")) => Some("elderly figure"),
        (Some("female"), _) => Some("woman"),
        (Some("male"), _) => Some("man"),
        _ => None,
    };
    match (label, trimmed.is_empty()) {
        (Some(presentation), true) => format!("a {presentation}"),
        (Some(presentation), false) => format!("{presentation}, {trimmed}"),
        (None, true) => "a figure".to_owned(),
        (None, false) => trimmed.to_owned(),
    }
}

/// Inputs for [`build_room_plate_prompt_with_conditions`] (`ALPHA-141`).
pub(super) struct RoomPlatePromptInput<'a> {
    pub(super) place_name: &'a str,
    pub(super) blueprint: &'a RoomBlueprint,
    pub(super) room_state: &'a RoomState,
    pub(super) visual_beat: &'a str,
    pub(super) heroes: &'a [SeatedHeroVisual],
    pub(super) npc_conditions: &'a BTreeMap<String, String>,
    pub(super) editing_base: bool,
    pub(super) camera_shot: CameraShot,
}

/// Deterministically builds a scene-plate prompt grounded in a place's locked [`RoomBlueprint`],
/// persistent [`RoomState`], and active [`CameraShot`] (`ALPHA-062`, `ALPHA-063`, `ALPHA-068`,
/// `ALPHA-071`, `ALPHA-091`, `ALPHA-122`, `ALPHA-123`):
/// - Emits camera lens/framing header (fresh or continuity re-frame), followed immediately by
///   `Current action:` (`visual_beat`), server-tracked [`PartyStaging`] with focal eye-line
///   direction, and anchored `Room occupants:` (by visual look without proper names) so live
///   action, posture, and visible NPCs are never clipped by verbose room geometry; then locked
///   architecture, lighting, materials/tones, entry threshold, fixed spatial zones, persistent
///   `state_changes`, capped inline hero summaries, gaze/eye-line rules, and photorealism closing
///   rules (heroes, gaze/eye-line, and closing always preserved before truncation).
#[cfg(test)]
pub(super) fn build_room_plate_prompt(
    place_name: &str,
    blueprint: &RoomBlueprint,
    room_state: &RoomState,
    visual_beat: &str,
    heroes: &[SeatedHeroVisual],
    editing_base: bool,
    camera_shot: CameraShot,
) -> String {
    let empty_conditions = BTreeMap::new();
    build_room_plate_prompt_with_conditions(RoomPlatePromptInput {
        place_name,
        blueprint,
        room_state,
        visual_beat,
        heroes,
        npc_conditions: &empty_conditions,
        editing_base,
        camera_shot,
    })
}

/// Room-blueprint scene-plate prompt builder that also injects persistent NPC `visual_condition`
/// wear clauses on top of matching occupants' descriptions (`ALPHA-141`).
#[cfg(test)]
pub(super) fn build_room_plate_prompt_with_conditions(input: RoomPlatePromptInput<'_>) -> String {
    build_room_plate_prompt_with_context(input, None, None)
}

/// Full room-blueprint scene-plate prompt composer powered by [`PromptBudgetConfig`],
/// [`WorldClock`] lighting, and optional composite Cast Sheet positional tags (`ALPHA-134`,
/// `ALPHA-156`).
pub(super) fn build_room_plate_prompt_with_context(
    input: RoomPlatePromptInput<'_>,
    world_clock: Option<&WorldClock>,
    cast_sheet_tags: Option<&BTreeMap<String, String>>,
) -> String {
    let RoomPlatePromptInput {
        place_name,
        blueprint,
        room_state,
        visual_beat,
        heroes,
        npc_conditions,
        editing_base,
        camera_shot,
    } = input;
    let style = BriefStyle::default();
    let place = place_name.trim();
    let mut camera_style = if editing_base {
        format!(
            "Re-frame this exact same room, lighting, architecture, and people from a fresh \
             camera angle using: {}. Edit this picture of {place} to show the next beat while \
             preserving the exact room architecture, exits, lighting, furniture zones, and \
             people: {} {place}.",
            camera_shot.lens_spec(),
            style.direction
        )
    } else {
        format!(
            "Camera & framing: {}. {} {place}.",
            camera_shot.lens_spec(),
            style.direction
        )
    };
    if let Some(clock) = world_clock {
        camera_style.push(' ');
        camera_style.push_str(&clock.plate_time_weather_line());
    }

    let zone_label = |zone_id: &str| -> String {
        blueprint
            .zones
            .iter()
            .find(|zone| zone.id == zone_id)
            .map_or_else(
                || zone_id.to_owned(),
                |zone| format!("{} ({})", zone.name.trim(), zone.screen_position.key()),
            )
    };

    let mut occupant_anchors: Vec<String> = Vec::new();
    let mut active_zone_ids: Vec<&str> = Vec::new();
    for occ in &room_state.occupants {
        let anchor = zone_label(&occ.zone_id);
        if !anchor.is_empty() && !occupant_anchors.contains(&anchor) {
            occupant_anchors.push(anchor);
        }
        if !active_zone_ids.contains(&occ.zone_id.as_str()) {
            active_zone_ids.push(occ.zone_id.as_str());
        }
    }
    if let PartyStaging::InZone { zone_id, .. } = &room_state.party_staging
        && !active_zone_ids.contains(&zone_id.as_str())
    {
        active_zone_ids.push(zone_id.as_str());
    }

    let mut action_staging = String::new();
    let beat = truncate_at_word_boundary(visual_beat.trim(), MAXIMUM_VISUAL_BEAT_CHARS);
    if !beat.is_empty() {
        action_staging.push_str("Current action: ");
        action_staging.push_str(&beat);
        if !beat.ends_with('.') {
            action_staging.push('.');
        }
        action_staging.push(' ');
    }
    match &room_state.party_staging {
        PartyStaging::Threshold { entrance } => {
            action_staging
                .push_str("Party staging: standing on foot together at the entrance threshold (");
            action_staging.push_str(entrance.trim());
            if occupant_anchors.is_empty() {
                action_staging.push_str(
                    "), never seated at a table, facing inward with gaze focused on the room's \
                     central focal point and current action before moving inward.",
                );
            } else {
                action_staging.push_str(
                    "), never seated at a table, facing inward with gaze locked on the active \
                     occupants at ",
                );
                action_staging.push_str(&occupant_anchors.join(", "));
                action_staging.push_str(" and the current action before moving inward.");
            }
        }
        PartyStaging::InZone { zone_id, posture } => {
            let trimmed_posture = posture.trim();
            if trimmed_posture.is_empty() {
                action_staging.push_str("Party staging: standing on foot at ");
                action_staging.push_str(&zone_label(zone_id));
                action_staging.push_str(", never seated at a table");
            } else {
                action_staging.push_str("Party staging: at ");
                action_staging.push_str(&zone_label(zone_id));
                action_staging.push_str(" (");
                action_staging.push_str(trimmed_posture);
                action_staging.push(')');
            }
            if occupant_anchors.is_empty() {
                action_staging.push_str(", facing the active focal point of the current action.");
            } else {
                action_staging.push_str(", oriented toward the active occupants at ");
                action_staging.push_str(&occupant_anchors.join(", "));
                action_staging.push_str(" and the current action.");
            }
        }
        PartyStaging::ForcedEvent { description } => {
            action_staging.push_str("Party staging: ");
            action_staging.push_str(description.trim().trim_end_matches('.'));
            action_staging.push_str(", all eyes snapped toward the sudden threat or focal action.");
        }
    }

    let has_cast_sheet = cast_sheet_tags.is_some_and(|tags| !tags.is_empty());
    let house_closing = format_house_closing(&style, has_cast_sheet);
    let remaining_after_core = MAXIMUM_SCENE_PROMPT_CHARS
        .saturating_sub(camera_style.trim().chars().count().min(1_080))
        .saturating_sub(house_closing.trim().chars().count())
        .saturating_sub(5);
    let action_floor_est = action_staging
        .trim()
        .chars()
        .count()
        .min(620)
        .min(remaining_after_core * 45 / 100);
    let cast_budget = (remaining_after_core.saturating_sub(action_floor_est) * 85 / 100).min(1_250);

    let hero_count = heroes.len().min(6);
    let total_cast = hero_count + room_state.occupants.len();
    let mut fixed_cast_overhead = 0_usize;
    if !room_state.occupants.is_empty() {
        fixed_cast_overhead += 135; // "Room occupants: . Visible heroes and occupants hold..."
        for occ in &room_state.occupants {
            fixed_cast_overhead += 10 + zone_label(&occ.zone_id).chars().count();
            if !occ.activity.trim().is_empty() {
                fixed_cast_overhead += 3 + occ.activity.trim().chars().count();
            }
            if let Some(tag) = cast_tag_for_npc(&occ.name, cast_sheet_tags) {
                fixed_cast_overhead += tag.chars().count() + 1;
            }
            if let Some(condition) = npc_condition_for(&occ.name, npc_conditions) {
                fixed_cast_overhead += 96 + condition.chars().count();
            }
        }
    }
    if hero_count > 0 {
        fixed_cast_overhead += 24; // "People in the scene: ."
        for hero in heroes.iter().take(6) {
            fixed_cast_overhead += 14; // "a person (); "
            if let Some(tag) = cast_sheet_tags.and_then(|tags| tags.get(&hero.persona_id)) {
                fixed_cast_overhead += tag.chars().count() + 1;
            }
            if let Some(cond) = hero
                .visual_condition
                .as_deref()
                .map(str::trim)
                .filter(|c| !c.is_empty())
            {
                fixed_cast_overhead +=
                    98 + cond.chars().count().min(MAXIMUM_VISUAL_CONDITION_CHARS);
            }
        }
    }
    let per_char_desc_cap = if total_cast > 0 {
        per_character_budget_chars(cast_budget, fixed_cast_overhead, total_cast)
            .clamp(18, MAXIMUM_HERO_INLINE_CHARS)
    } else {
        MAXIMUM_HERO_INLINE_CHARS
    };

    let mut cast_parts = Vec::new();
    if !room_state.occupants.is_empty() {
        let figures: Vec<String> = room_state
            .occupants
            .iter()
            .map(|occ| {
                let raw_look = npc_look_with_profile(
                    &occ.look,
                    occ.voice_gender.as_deref(),
                    occ.voice_age.as_deref(),
                );
                let look = truncate_at_word_boundary(&raw_look, per_char_desc_cap);
                let anchor = zone_label(&occ.zone_id);
                let activity = occ.activity.trim();
                let prefix = cast_tag_for_npc(&occ.name, cast_sheet_tags)
                    .map_or_else(String::new, |tag| format!("{tag} "));
                let mut figure = if activity.is_empty() {
                    format!("{prefix}{look} at {anchor}")
                } else {
                    format!("{prefix}{look} at {anchor} ({activity})")
                };
                if let Some(condition) = npc_condition_for(&occ.name, npc_conditions) {
                    figure.push_str(
                        " — CURRENT PHYSICAL CONDITION visibly rendered on top of their locked \
                         reference face and clothing: ",
                    );
                    figure.push_str(&condition);
                }
                figure
            })
            .collect();
        cast_parts.push(format!(
            "Room occupants: {}. Visible heroes and occupants hold coherent mutual eye-lines \
             focused on the active exchange or focal action.",
            figures.join("; ")
        ));
    }
    let heroes_line = format_heroes_manifest(heroes, cast_sheet_tags, per_char_desc_cap);
    if !heroes_line.is_empty() {
        cast_parts.push(heroes_line);
    }

    let mut room_parts = Vec::new();
    if !blueprint.architecture.trim().is_empty() {
        room_parts.push(format!("Architecture: {}.", blueprint.architecture.trim()));
    }
    if !blueprint.lighting.trim().is_empty() {
        room_parts.push(format!("Lighting: {}.", blueprint.lighting.trim()));
    }
    if !blueprint.palette.trim().is_empty() {
        room_parts.push(format!(
            "Materials and tones: {}.",
            blueprint.palette.trim()
        ));
    }
    if !blueprint.entry_threshold.trim().is_empty() {
        room_parts.push(format!(
            "Entry threshold: {}.",
            blueprint.entry_threshold.trim()
        ));
    }
    if !blueprint.zones.is_empty() {
        // Prioritize occupied zones and the active party zone ahead of empty background zones.
        let mut ordered_zones: Vec<&crate::world::atlas::RoomZone> = blueprint
            .zones
            .iter()
            .take(MAXIMUM_ZONES_PER_ROOM)
            .collect();
        ordered_zones.sort_by_key(|zone| usize::from(!active_zone_ids.contains(&zone.id.as_str())));
        let zones: Vec<String> = ordered_zones
            .into_iter()
            .map(|zone| {
                let desc = zone.description.trim();
                if desc.is_empty() {
                    format!("{} ({})", zone.name.trim(), zone.screen_position.key())
                } else {
                    format!(
                        "{} ({}): {desc}",
                        zone.name.trim(),
                        zone.screen_position.key()
                    )
                }
            })
            .collect();
        room_parts.push(format!("Layout zones: {}.", zones.join("; ")));
    }
    if !blueprint.discovered_features.is_empty() {
        let features: Vec<&str> = blueprint
            .discovered_features
            .iter()
            .map(String::as_str)
            .map(str::trim)
            .filter(|feature| !feature.is_empty())
            .collect();
        if !features.is_empty() {
            room_parts.push(format!(
                "Discovered room features: {}.",
                features.join("; ")
            ));
        }
    }

    let state_changes = if room_state.state_changes.is_empty() {
        String::new()
    } else {
        let newest_first: Vec<&str> = room_state
            .state_changes
            .iter()
            .rev()
            .map(String::as_str)
            .collect();
        format!("Persistent room changes: {}.", newest_first.join("; "))
    };

    let sections = ScenePromptSections {
        camera_style,
        action_staging,
        cast_manifest: cast_parts.join(" "),
        room_geometry: room_parts.join(" "),
        state_changes,
        house_closing,
    };
    let config = build_budget_config(&sections);
    compose_scene_prompt(&sections, &config).text
}

fn build_budget_config(sections: &ScenePromptSections) -> PromptBudgetConfig {
    let camera_len = sections.camera_style.trim().chars().count().min(1_080);
    let closing_len = sections.house_closing.trim().chars().count();
    let sep_reserve = 5_usize;
    let remaining = MAXIMUM_SCENE_PROMPT_CHARS
        .saturating_sub(camera_len)
        .saturating_sub(closing_len)
        .saturating_sub(sep_reserve);

    let action_need = sections.action_staging.trim().chars().count();
    let cast_need = sections.cast_manifest.trim().chars().count();
    let action_floor = action_need.min(620).min(remaining * 45 / 100);
    let after_action = remaining.saturating_sub(action_floor);
    let cast_floor = cast_need.min(1_250).min(after_action * 85 / 100);
    let after_cast = after_action.saturating_sub(cast_floor);
    let room_floor = (after_cast * 70 / 100).min(660);
    let state_floor = after_cast.saturating_sub(room_floor).min(260);

    PromptBudgetConfig {
        maximum_chars: MAXIMUM_SCENE_PROMPT_CHARS,
        camera_style_floor_chars: camera_len,
        action_staging_floor_chars: action_floor,
        action_staging_ceiling_chars: action_floor.max(640),
        cast_manifest_floor_chars: cast_floor,
        cast_manifest_ceiling_chars: cast_floor.max(1_500),
        room_geometry_floor_chars: room_floor,
        room_geometry_ceiling_chars: room_floor.max(900),
        state_changes_floor_chars: state_floor,
        state_changes_ceiling_chars: state_floor.max(300),
        house_closing_floor_chars: closing_len,
    }
}

fn cast_tag_for_npc<'a>(
    npc_name: &str,
    cast_sheet_tags: Option<&'a BTreeMap<String, String>>,
) -> Option<&'a str> {
    let tags = cast_sheet_tags?;
    let slug = Speech::npc_voice_slug(npc_name)?;
    tags.get(&slug).map(String::as_str)
}

fn format_heroes_manifest(
    heroes: &[SeatedHeroVisual],
    cast_sheet_tags: Option<&BTreeMap<String, String>>,
    desc_cap: usize,
) -> String {
    if heroes.is_empty() {
        return String::new();
    }
    let figures: Vec<String> = heroes
        .iter()
        .take(6)
        .map(|hero| {
            let summary = truncate_at_word_boundary(hero.description.trim(), desc_cap);
            let prefix = cast_sheet_tags
                .and_then(|tags| tags.get(&hero.persona_id))
                .map_or_else(String::new, |tag| format!("{tag} "));
            match hero
                .visual_condition
                .as_deref()
                .map(str::trim)
                .filter(|cond| !cond.is_empty())
                .map(|cond| truncate_chars(cond, MAXIMUM_VISUAL_CONDITION_CHARS))
            {
                Some(condition) => format!(
                    "{prefix}a person ({summary}; CURRENT PHYSICAL CONDITION — visibly render on \
                     top of their locked reference face and clothing: {condition})"
                ),
                None => format!("{prefix}a person ({summary})"),
            }
        })
        .collect();
    format!("People in the scene: {}.", figures.join("; "))
}

fn format_house_closing(style: &BriefStyle, has_cast_sheet: bool) -> String {
    let mut closing = String::new();
    closing.push_str(HOUSE_EYE_LINE_DIRECTION);
    closing.push(' ');
    closing.push_str(HOUSE_POSTURE_DIRECTION);
    if has_cast_sheet {
        closing.push(' ');
        closing.push_str(CAST_SHEET_CLOSING_GUARD);
    }
    closing.push(' ');
    closing.push_str(&style.writing);
    closing.push(' ');
    closing.push_str(HOUSE_PHOTOREALISM_CLOSING);
    closing
}

fn house_avoid_terms(with_cast_sheet: bool) -> Vec<String> {
    house_avoid_terms_for_strategy(with_cast_sheet, SceneVisualStrategy::FullScreenReference)
}

fn house_avoid_terms_for_strategy(
    with_cast_sheet: bool,
    strategy: SceneVisualStrategy,
) -> Vec<String> {
    house_avoid_terms_for_strategy_with_lua(with_cast_sheet, strategy, None)
}

fn house_avoid_terms_for_strategy_with_lua(
    with_cast_sheet: bool,
    strategy: SceneVisualStrategy,
    lua_avoid_terms: Option<&[String]>,
) -> Vec<String> {
    let mut avoid = BriefStyle::default().avoid;
    for extra in ["watermarks", "explicit content"] {
        if !avoid.iter().any(|item| item == extra) {
            avoid.push(extra.to_owned());
        }
    }
    if with_cast_sheet {
        for term in CAST_SHEET_AVOID_TERMS {
            if !avoid.iter().any(|item| item == term) {
                avoid.push(term.to_owned());
            }
        }
    }
    if strategy.is_composition() {
        let custom_terms = lua_avoid_terms.filter(|terms| !terms.is_empty());
        if let Some(terms) = custom_terms {
            for term in terms {
                let cleaned = term.trim();
                if !cleaned.is_empty() && !avoid.iter().any(|item| item == cleaned) {
                    avoid.push(cleaned.to_owned());
                }
            }
        } else {
            for term in COMPOSITION_AVOID_TERMS {
                if !avoid.iter().any(|item| item == term) {
                    avoid.push((*term).to_owned());
                }
            }
        }
    }
    avoid
}

/// Normalizes a freeform location, POV, or lighting token into a lowercase ASCII cache segment.
fn normalize_cache_token(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    out.trim_matches('-').to_owned()
}

/// Derives a deterministic lighting-band token from [`WorldClock`] (`period` + optional weather)
/// so time-of-day or weather shifts invalidate cached [`SceneVisualStrategy::Composition`]
/// background plates while pure dialogue turns share the same key.
#[must_use]
pub(super) fn lighting_band_from_clock(clock: Option<&WorldClock>) -> String {
    let Some(clock) = clock else {
        return "default".to_owned();
    };
    let period = clock.period.key();
    let weather = normalize_cache_token(&clock.weather);
    if weather.is_empty() {
        period.to_owned()
    } else {
        format!("{period}-{weather}")
    }
}

/// Deterministic cache key (`location_key + pov_id + lighting_band`) shared across multi-POV
/// [`SceneVisualStrategy::Composition`] background plates so dialogue/speaker turns never trigger
/// redundant background regeneration.
#[must_use]
pub(super) fn background_plate_cache_key(
    location_key: &str,
    pov_id: Option<&str>,
    lighting_band: Option<&str>,
) -> String {
    let loc = normalize_cache_token(location_key);
    let loc_part = if loc.is_empty() {
        "unknown"
    } else {
        loc.as_str()
    };
    let pov = pov_id.map(normalize_cache_token).unwrap_or_default();
    let pov_part = if pov.is_empty() {
        "default"
    } else {
        pov.as_str()
    };
    let light = lighting_band.map(normalize_cache_token).unwrap_or_default();
    let light_part = if light.is_empty() {
        "default"
    } else {
        light.as_str()
    };
    format!("{loc_part}::{pov_part}::{light_part}")
}

/// Pure decision helper for [`SceneVisualStrategy::Composition`] background plate triggers:
/// renders only on location change, location mismatch, missing room anchor, physical room
/// disruption (`room_plate_dirty`), or a changed deterministic background cache key
/// (`location_key + pov_id + lighting_band`)—never on pure dialogue or speaker changes.
#[must_use]
pub(super) const fn should_render_composition_plate(
    location_changed: bool,
    plate_location_mismatch: bool,
    has_room_anchor: bool,
    room_plate_dirty: bool,
    active_or_in_flight_key_matches: bool,
) -> bool {
    if location_changed || plate_location_mismatch || !has_room_anchor || room_plate_dirty {
        return true;
    }
    !active_or_in_flight_key_matches
}

/// Structured inputs for [`build_composition_background_prompt`] in
/// [`SceneVisualStrategy::Composition`] mode.
pub(super) struct BackgroundPlatePromptInput<'a> {
    pub(super) location: &'a str,
    pub(super) atmosphere: &'a str,
    pub(super) blueprint: Option<&'a RoomBlueprint>,
    pub(super) room_state: Option<&'a RoomState>,
    pub(super) camera_shot: CameraShot,
    pub(super) world_clock: Option<&'a WorldClock>,
    pub(super) pov_id: Option<&'a str>,
    pub(super) style_anchor: Option<&'a str>,
}

/// Queries hot-reloadable `prompts.lua` for the active empty-environment scene-plate direction.
/// Returns `None` when Lua is disabled, errors, or yields an empty direction (fail-closed fallback
/// to [`COMPOSITION_EMPTY_ENVIRONMENT_DIRECTION`]).
pub(super) fn resolve_lua_scene_plate_direction(
    app: &AppState,
    location_id: &str,
    location_name: &str,
    world_clock: Option<&WorldClock>,
    is_indoor: bool,
) -> Option<String> {
    let input = df_roleplay_script::PromptPolicyInput {
        location_id: location_id.to_owned(),
        location_name: location_name.to_owned(),
        lighting_band: lighting_band_from_clock(world_clock),
        weather: world_clock
            .map(|clock| clock.weather.clone())
            .unwrap_or_default(),
        is_indoor,
        ..df_roleplay_script::PromptPolicyInput::default()
    };
    app.narrative()
        .lua_runtime()
        .eval_prompt_policy(Some(app), &input)
        .map(|policy| policy.scene_plate_direction.trim().to_owned())
        .filter(|dir| !dir.is_empty())
}

/// Builds an environment-only background plate prompt for [`SceneVisualStrategy::Composition`].
/// Explicitly omits all heroes, NPCs, party staging, and character eye-line/posture directives,
/// enforcing an empty architectural backdrop with open lower-mid foreground space for character
/// cutouts.
pub(super) fn build_composition_background_prompt(input: BackgroundPlatePromptInput<'_>) -> String {
    build_composition_background_prompt_with_direction(input, None)
}

/// Like [`build_composition_background_prompt`], but accepts an optional hot-reloaded direction
/// from `prompts.lua` (`scene_plate_direction`), falling back to
/// [`COMPOSITION_EMPTY_ENVIRONMENT_DIRECTION`] when `None` or empty.
pub(super) fn build_composition_background_prompt_with_direction(
    input: BackgroundPlatePromptInput<'_>,
    lua_direction: Option<&str>,
) -> String {
    let empty_env_direction = lua_direction
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .unwrap_or(COMPOSITION_EMPTY_ENVIRONMENT_DIRECTION);
    let style = BriefStyle::default();
    let place = input.location.trim();
    let mut camera_style = format!(
        "Camera & framing: {}. {} {place}.",
        input.camera_shot.lens_spec(),
        style.direction
    );
    if let Some(pov) = input.pov_id.map(str::trim).filter(|text| !text.is_empty()) {
        camera_style.push_str(" Camera POV: ");
        camera_style.push_str(pov);
        if !pov.ends_with('.') {
            camera_style.push('.');
        }
    }
    if let Some(anchor) = input
        .style_anchor
        .map(str::trim)
        .filter(|text| !text.is_empty())
    {
        camera_style.push_str(" Visual style anchor: ");
        camera_style.push_str(anchor);
        if !anchor.ends_with('.') {
            camera_style.push('.');
        }
    }
    if let Some(clock) = input.world_clock {
        camera_style.push(' ');
        camera_style.push_str(&clock.plate_time_weather_line());
    }

    let atmosphere = truncate_at_word_boundary(input.atmosphere.trim(), MAXIMUM_VISUAL_BEAT_CHARS);
    let action_staging = if atmosphere.is_empty() {
        empty_env_direction.to_owned()
    } else if atmosphere.ends_with('.') {
        format!("Environment atmosphere: {atmosphere} {empty_env_direction}")
    } else {
        format!("Environment atmosphere: {atmosphere}. {empty_env_direction}")
    };

    let mut room_parts = Vec::new();
    if let Some(blueprint) = input.blueprint {
        if !blueprint.architecture.trim().is_empty() {
            room_parts.push(format!("Architecture: {}.", blueprint.architecture.trim()));
        }
        if !blueprint.lighting.trim().is_empty() {
            room_parts.push(format!("Lighting: {}.", blueprint.lighting.trim()));
        }
        if !blueprint.palette.trim().is_empty() {
            room_parts.push(format!(
                "Materials and tones: {}.",
                blueprint.palette.trim()
            ));
        }
        if !blueprint.entry_threshold.trim().is_empty() {
            room_parts.push(format!(
                "Entry threshold: {}.",
                blueprint.entry_threshold.trim()
            ));
        }
        if !blueprint.zones.is_empty() {
            let zones: Vec<String> = blueprint
                .zones
                .iter()
                .take(MAXIMUM_ZONES_PER_ROOM)
                .map(|zone| {
                    let desc = zone.description.trim();
                    if desc.is_empty() {
                        format!("{} ({})", zone.name.trim(), zone.screen_position.key())
                    } else {
                        format!(
                            "{} ({}): {desc}",
                            zone.name.trim(),
                            zone.screen_position.key()
                        )
                    }
                })
                .collect();
            room_parts.push(format!("Layout zones: {}.", zones.join("; ")));
        }
        if !blueprint.discovered_features.is_empty() {
            let features: Vec<&str> = blueprint
                .discovered_features
                .iter()
                .map(String::as_str)
                .map(str::trim)
                .filter(|feature| !feature.is_empty())
                .collect();
            if !features.is_empty() {
                room_parts.push(format!(
                    "Discovered room features: {}.",
                    features.join("; ")
                ));
            }
        }
    }

    let state_changes = input
        .room_state
        .filter(|rs| !rs.state_changes.is_empty())
        .map(|rs| {
            let newest_first: Vec<&str> =
                rs.state_changes.iter().rev().map(String::as_str).collect();
            format!("Persistent room changes: {}.", newest_first.join("; "))
        })
        .unwrap_or_default();

    let house_closing = format!(
        "{empty_env_direction} {} {HOUSE_PHOTOREALISM_CLOSING}",
        style.writing
    );
    let sections = ScenePromptSections {
        camera_style,
        action_staging,
        cast_manifest: String::new(),
        room_geometry: room_parts.join(" "),
        state_changes,
        house_closing,
    };
    let config = build_budget_config(&sections);
    compose_scene_prompt(&sections, &config).text
}

/// Optional metadata carried on a [`SceneVisualStrategy::Composition`] background plate request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct BackgroundPlateOptions {
    pub(super) pov_id: Option<String>,
    pub(super) style_anchor: Option<String>,
    pub(super) cache_key: String,
}

/// Resolved reference-attachment and post-render scan plan for a scene-plate request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PlateReferencePlan {
    pub(super) cast_sources: Vec<CastRefSource>,
    pub(super) use_cast_sheet: bool,
    pub(super) fallback_attached_refs: Vec<String>,
    pub(super) fallback_dropped_refs: Vec<String>,
    pub(super) run_sam3_scan: bool,
}

/// Computes which character references (if any) and whether SAM3 scanning apply for `strategy`.
/// In [`SceneVisualStrategy::Composition`] mode, skips all character reference images and SAM3
/// scanning so diffusion models never hallucinate people into the empty room plate.
pub(super) fn resolve_plate_reference_plan(
    strategy: SceneVisualStrategy,
    media_dir: &Path,
    atlas: Option<&crate::world::atlas::WorldAtlas>,
    heroes: &[SeatedHeroVisual],
    scene_npcs: &[SceneNpc],
    ref_room: usize,
) -> PlateReferencePlan {
    if strategy.is_composition() {
        return PlateReferencePlan {
            cast_sources: Vec::new(),
            use_cast_sheet: false,
            fallback_attached_refs: Vec::new(),
            fallback_dropped_refs: Vec::new(),
            run_sam3_scan: false,
        };
    }
    let cast_sources = collect_cast_reference_sources(media_dir, atlas, heroes, scene_npcs);
    let use_cast_sheet = should_use_cast_sheet(cast_sources.len(), ref_room);
    let mut fallback_attached_refs = Vec::new();
    let mut fallback_dropped_refs = Vec::new();
    for source in &cast_sources {
        if fallback_attached_refs.len() < ref_room {
            fallback_attached_refs.push(source.media_file.clone());
        } else {
            fallback_dropped_refs.push(source.media_file.clone());
        }
    }
    PlateReferencePlan {
        cast_sources,
        use_cast_sheet,
        fallback_attached_refs,
        fallback_dropped_refs,
        run_sam3_scan: true,
    }
}

/// One visual cast member eligible for a composite Cast Reference Contact Sheet (`ALPHA-134`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CastRefSource {
    pub(super) key: String,
    pub(super) role: CastRole,
    pub(super) label: String,
    pub(super) media_file: String,
}

/// Result of [`ensure_cast_contact_sheet`], referencing a cached `cast-<16hex>.png` file in
/// `media_dir`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PreparedCastSheet {
    pub(super) filename: String,
    pub(super) count: usize,
    pub(super) cached: bool,
    pub(super) skipped_count: usize,
}

/// Returns `true` when `cast_count` visual cast members exceed the available individual reference
/// slots `ref_room` and should be stitched into a single composite Cast Reference Contact Sheet
/// (preserving full-resolution individual hero references whenever all cast members fit).
#[must_use]
pub(super) fn should_use_cast_sheet(cast_count: usize, ref_room: usize) -> bool {
    ref_room >= 1 && cast_count >= 2 && cast_count > ref_room
}

/// Collects up to [`MAXIMUM_CAST_ENTRIES`] deduplicated visual cast reference sources (seated
/// heroes with `reference_picture` first, followed by active `scene_npcs` with cached portraits
/// in `atlas` existing on disk).
pub(super) fn collect_cast_reference_sources(
    media_dir: &Path,
    atlas: Option<&crate::world::atlas::WorldAtlas>,
    heroes: &[SeatedHeroVisual],
    scene_npcs: &[SceneNpc],
) -> Vec<CastRefSource> {
    let mut sources = Vec::new();
    let mut seen_files: Vec<String> = Vec::new();

    for hero in heroes {
        if sources.len() >= MAXIMUM_CAST_ENTRIES {
            break;
        }
        let Some(picture) = hero
            .reference_picture
            .as_deref()
            .filter(|file| is_existing_media_picture(media_dir, file))
        else {
            continue;
        };
        if seen_files.iter().any(|existing| existing == picture) {
            continue;
        }
        seen_files.push(picture.to_owned());
        sources.push(CastRefSource {
            key: hero.persona_id.clone(),
            role: CastRole::Hero,
            label: truncate_at_word_boundary(hero.description.trim(), 72),
            media_file: picture.to_owned(),
        });
    }

    if let Some(world) = atlas {
        for npc in scene_npcs {
            if sources.len() >= MAXIMUM_CAST_ENTRIES {
                break;
            }
            let Some(slug) = Speech::npc_voice_slug(&npc.name) else {
                continue;
            };
            let Some(portrait) = world
                .npc_portrait(&npc.name)
                .filter(|file| is_existing_media_picture(media_dir, file))
            else {
                continue;
            };
            if seen_files.iter().any(|existing| existing == portrait) {
                continue;
            }
            seen_files.push(portrait.to_owned());
            let look = npc_look_with_profile(
                &npc.look,
                Some(npc.voice_gender.key()),
                Some(npc.voice_age.key()),
            );
            sources.push(CastRefSource {
                key: slug,
                role: CastRole::Npc,
                label: truncate_at_word_boundary(&look, 72),
                media_file: portrait.to_owned(),
            });
        }
    }
    sources
}

/// Deterministic row-major `[sheet <position>]` tags matching `df_imagery::cast_sheet`'s exact
/// adaptive grid layout for `1..=10` entries.
#[must_use]
pub(super) fn cast_sheet_position_tags(count: usize) -> Vec<String> {
    let (columns, rows): (u32, u32) = match count {
        0 => return Vec::new(),
        1 => (1, 1),
        2 => (2, 1),
        3 => (3, 1),
        4 => (4, 1),
        5 | 6 => (3, 2),
        7 | 8 => (4, 2),
        _ => (5, 2),
    };
    (0..count.min(MAXIMUM_CAST_ENTRIES))
        .map(|index| {
            let idx = u32::try_from(index).unwrap_or(0);
            let column = idx % columns;
            let row = idx / columns;
            let position = if rows == 1 {
                match (columns, column) {
                    (1, _) => "center".to_owned(),
                    (2, 0) => "left".to_owned(),
                    (2, _) => "right".to_owned(),
                    (3, 0) => "left".to_owned(),
                    (3, 1) => "center".to_owned(),
                    (3, _) => "right".to_owned(),
                    (4, 0) => "far-left".to_owned(),
                    (4, 1) => "center-left".to_owned(),
                    (4, 2) => "center-right".to_owned(),
                    (4, _) => "far-right".to_owned(),
                    _ => format!("slot-{}", column + 1),
                }
            } else {
                let prefix = if row == 0 { "top" } else { "bottom" };
                match (columns, column) {
                    (3, 0) => format!("{prefix}-left"),
                    (3, 1) => format!("{prefix}-center"),
                    (3, _) => format!("{prefix}-right"),
                    _ => format!("{prefix}-{}", column + 1),
                }
            };
            format!("[sheet {position}]")
        })
        .collect()
}

/// Computes positional `[sheet <pos>]` tags keyed by `hero.persona_id` / `npc_slug` whenever the
/// current render will use a composite Cast Reference Contact Sheet.
pub(super) fn resolve_cast_sheet_tags(
    app: &AppState,
    heroes: &[SeatedHeroVisual],
    scene_npcs: &[SceneNpc],
    has_base: bool,
) -> BTreeMap<String, String> {
    let media_dir = media_directory(app.playground().files());
    let ref_room = app
        .image_generator()
        .backend_limits()
        .maximum_pictures
        .saturating_sub(usize::from(has_base));
    let atlas = app.narrative().atlas_snapshot();
    let sources = collect_cast_reference_sources(&media_dir, atlas.as_ref(), heroes, scene_npcs);
    if !should_use_cast_sheet(sources.len(), ref_room) {
        return BTreeMap::new();
    }
    let tags = cast_sheet_position_tags(sources.len());
    sources
        .into_iter()
        .zip(tags)
        .map(|(source, tag)| (source.key, tag))
        .collect()
}

/// Recovers the [`CameraShot`] encoded into a scene-plate prompt by [`CameraShot::lens_spec`],
/// falling back to [`CameraShot::MediumEnsemble`] when a caller supplies a custom prompt.
#[must_use]
pub(super) fn camera_shot_from_prompt(prompt: &str) -> CameraShot {
    CameraShot::ALL
        .into_iter()
        .find(|shot| prompt.contains(shot.lens_spec()))
        .unwrap_or(CameraShot::MediumEnsemble)
}

/// Default [`CastSheetOptions`] matching Look Studio's neutral `#D8D8D8` matte and shot-aware
/// single-view extraction (`Front` for close-ups, `ThreeQuarter` for ensemble/wide shots).
#[must_use]
pub(super) fn cast_sheet_options_for_shot(camera_shot: CameraShot) -> CastSheetOptions {
    let tile_view = match camera_shot {
        CameraShot::TwoShot | CameraShot::TightDramatic => SheetView::Front,
        _ => SheetView::ThreeQuarter,
    };
    CastSheetOptions {
        tile_view,
        background_rgb: STUDIO_MATTE_RGB,
        gutter_px: DEFAULT_GUTTER_PX,
        skip_corrupt: true,
    }
}

/// Builds or reuses a content-addressed `$0` composite Cast Reference Contact Sheet PNG
/// (`cast-<16hex>.png`) under `media_dir`. Runs blocking image I/O — call via `spawn_blocking`.
pub(super) fn ensure_cast_contact_sheet(
    media_dir: &Path,
    sources: &[CastRefSource],
    options: CastSheetOptions,
) -> Result<PreparedCastSheet, &'static str> {
    let mut entries = Vec::with_capacity(sources.len());
    for source in sources.iter().take(MAXIMUM_CAST_ENTRIES) {
        let Ok(image_bytes) = std::fs::read(media_dir.join(&source.media_file)) else {
            continue;
        };
        entries.push(CastEntry {
            label: source.label.clone(),
            role: source.role,
            image_bytes,
        });
    }
    if entries.is_empty() {
        return Err("no_readable_sources");
    }
    let cache_key = cast_sheet_cache_key_with_options(&entries, &options);
    let filename = format!("{cache_key}.png");
    if is_existing_media_picture(media_dir, &filename) {
        return Ok(PreparedCastSheet {
            filename,
            count: entries.len(),
            cached: true,
            skipped_count: 0,
        });
    }
    let sheet = build_cast_sheet_with_options(&entries, &options).map_err(|_| "compose_failed")?;
    crate::atomic_file::write_atomically(media_dir, &filename, &sheet.png_bytes)
        .map_err(|_| "write_failed")?;
    Ok(PreparedCastSheet {
        filename,
        count: sheet.slots.len(),
        cached: false,
        skipped_count: sheet.skipped_count,
    })
}

fn truncate_chars(text: &str, maximum_chars: usize) -> String {
    if text.chars().count() <= maximum_chars {
        return text.to_owned();
    }
    text.chars().take(maximum_chars).collect()
}

pub(super) fn next_plate_media_name(app: &AppState, place_id: &str, kind: &str) -> String {
    let ordinal = NEXT_PLATE_ORDINAL.fetch_add(1, Ordering::Relaxed);
    let epoch_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs());
    let prefix = app
        .session_tag()
        .filter(|tag| {
            tag.chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '-')
        })
        .map(|tag| format!("{tag}-"))
        .unwrap_or_default();
    let clean_kind: String = kind
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '-')
        .take(12)
        .collect();
    let slug = crate::world::atlas::plate_place_slug(place_id);
    format!("plate-{prefix}{clean_kind}-{slug}-{epoch_secs}-{ordinal}")
}

/// Parameters for spawning one live scene-plate render job.
pub(super) struct PlateRenderSpec {
    pub(super) kind: &'static str,
    pub(super) title_indicator: &'static str,
    pub(super) place_id: String,
    pub(super) turn_number: u64,
    pub(super) location: String,
    pub(super) prompt: String,
    pub(super) heroes: Vec<SeatedHeroVisual>,
    pub(super) scene_npcs: Vec<SceneNpc>,
    pub(super) continuity_base: Option<String>,
}

/// Returns `CueKind::Quiet` changes for every currently active anchored bubble in the playground's
/// roleplay overlay plus any `extra_regions`, excluding every label in `keep_regions`
/// (`ALPHA-127`).
pub(super) fn quiet_anchored_bubbles_changes(
    app: &AppState,
    extra_regions: &[String],
    keep_regions: &[&str],
) -> Vec<SceneChange> {
    quiet_anchored_bubbles_changes_with_policy(app, extra_regions, keep_regions, false)
}

/// Variant of [`quiet_anchored_bubbles_changes`] that preserves actively speaking anchored bubbles
/// (`tone != BubbleTone::Thought` with non-empty `speaker` and `line`) when
/// `preserve_active_speaking` is `true`, while still clearing `Thinking` and orphaned non-speaking
/// bubbles (`ALPHA-166`).
pub(super) fn quiet_anchored_bubbles_changes_with_policy(
    app: &AppState,
    extra_regions: &[String],
    keep_regions: &[&str],
    preserve_active_speaking: bool,
) -> Vec<SceneChange> {
    let mut seen: Vec<String> = Vec::new();
    let mut changes = Vec::new();
    let mut push_if_needed = |region: &str| {
        if !df_scene_layout::is_character_name(region)
            || keep_regions.contains(&region)
            || seen.iter().any(|existing| existing == region)
        {
            return;
        }
        seen.push(region.to_owned());
        changes.push(SceneChange::Screen {
            edit: ScreenEdit::Cue {
                cue: CharacterCue {
                    character: region.to_owned(),
                    display_name: None,
                    kind: CueKind::Quiet,
                },
            },
        });
    };
    if let Edit::Set(ref card) = app.playground().snapshot().scene.roleplay {
        for bubble in &card.bubbles {
            if let Some(anchor) = bubble.anchor.as_ref() {
                let is_active_speaking = preserve_active_speaking
                    && bubble.tone != BubbleTone::Thought
                    && !bubble.speaker.trim().is_empty()
                    && !bubble.line.trim().is_empty();
                if is_active_speaking {
                    continue;
                }
                push_if_needed(&anchor.region);
            }
        }
    }
    for region in extra_regions {
        push_if_needed(region);
    }
    changes
}

/// Looks up a previously rendered, on-disk cached plate matching the opening location/biome
/// (`atlas.current_node().cached_plate`, or the newest `plate-*.png` in `media_dir` whose
/// filename matches the opening place slug) so `open_opening_scene` never leaves the moonlit
/// indoor lobby hall (`tv-lobby-hall.png`) visible during an outdoor or mismatched opening
/// narration (`#15`).
pub(super) fn find_cached_opening_plate(
    media_dir: &Path,
    atlas: &crate::world::atlas::WorldAtlas,
    place_id: &str,
    place_name: &str,
) -> Option<String> {
    if let Some(cached) = atlas
        .current_node()
        .and_then(|node| node.cached_plate.as_ref())
        && cached.media != crate::narrative::OPENING_BACKDROP
        && is_existing_media_picture(media_dir, &cached.media)
    {
        return Some(cached.media.clone());
    }

    let mut slugs: Vec<String> = Vec::new();
    for candidate in [place_id, place_name] {
        let slug = crate::world::atlas::plate_place_slug(candidate);
        if !slug.is_empty() && slug != "scene" && !slugs.contains(&slug) {
            slugs.push(slug);
        }
    }
    if slugs.is_empty() {
        return None;
    }

    let entries = std::fs::read_dir(media_dir).ok()?;
    let mut best: Option<(std::time::SystemTime, String)> = None;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !name.starts_with("plate-") || !name.ends_with(".png") {
            continue;
        }
        if name == crate::narrative::OPENING_BACKDROP || check_picture_name(name).is_err() {
            continue;
        }
        let matches_slug = slugs
            .iter()
            .any(|slug| name.contains(&format!("-{slug}-")));
        if !matches_slug {
            continue;
        }
        let modified = entry
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
        if best
            .as_ref()
            .is_none_or(|(best_time, _)| modified > *best_time)
        {
            best = Some((modified, name.to_owned()));
        }
    }
    best.map(|(_, name)| name)
}

/// Immediately restores a clean cached scene plate and its stored SAM3 `<media>.layout.json` on
/// backtrack (`<100ms`, `$0`, Living Atlas Phase 1B). Returns `false` if the cached PNG is not on
/// disk or cannot be applied so the caller can fall back to rendering.
pub(super) async fn restore_cached_plate(
    app: &Arc<AppState>,
    plate_slot: &Arc<PlateSlot>,
    place_id: &str,
    location: &str,
    media: &str,
) -> bool {
    let files = app.playground().files();
    let media_dir = media_directory(files);
    if !is_existing_media_picture(&media_dir, media)
        || !crate::world::atlas::plate_media_matches_place(media, place_id)
    {
        return false;
    }

    // Abort any prior location's in-flight render or SAM3 scan so it cannot overwrite the restore.
    let prior_indicator = plate_slot.active_indicator_text();
    plate_slot.stop_plate_tasks();
    let layouts_dir = files.assets().join(LAYOUT_DIRECTORY);
    let media_for_task = media.to_owned();
    let layout = tokio::task::spawn_blocking(move || {
        crate::seat::live_state::load_plate_layout(&media_dir, &layouts_dir, &media_for_task)
    })
    .await
    .ok()
    .flatten();
    let has_layout = layout.is_some();

    let mut changes = quiet_anchored_bubbles_changes(app, &[], &[]);
    changes.push(SceneChange::Image {
        slot: ImageSlot::TvBackdrop,
        media: media.to_owned(),
        caption: None,
        rotation_degrees: 0,
        slide: None,
        layout: layout.clone(),
        plate: PlateKind::Room,
    });
    if crate::playground::apply_scene_changes(app, changes)
        .await
        .is_err()
    {
        return false;
    }

    plate_slot.seed_restored(location.to_owned(), media.to_owned(), layout);
    clear_plate_indicator_if_matching(app, PAINTING_SCENE_TITLE).await;
    clear_plate_indicator_if_matching(app, UPDATING_SCENE_TITLE).await;
    if let Some(title) = prior_indicator
        && title != PAINTING_SCENE_TITLE
        && title != UPDATING_SCENE_TITLE
    {
        clear_plate_indicator_if_matching(app, &title).await;
    }
    if has_layout && !place_id.is_empty() {
        let _ = app
            .narrative()
            .with_atlas_mut(|atlas| atlas.set_plate_has_layout(place_id, true));
    }
    app.record_line_and_echo(format!(
        "NARRATIVE scene_plate_restored place_id={place_id} media={media} layout={has_layout}"
    ));
    app.record_line_and_echo(format!(
        "NARRATIVE scene_plate_ready kind=cached strategy=cached media={media} count=0 \
         location={location:?}"
    ));
    true
}

/// Spawns a bounded, session-owned task that renders `spec` at native `1536x1024` (3:2) landscape
/// aspect with seated hero references (and optional previous-plate base for same-location
/// continuity). Any earlier in-flight plate task in `plate_slot` is aborted immediately, and any
/// late-finishing superseded plate is discarded with `NARRATIVE plate_discarded`.
pub(super) fn spawn_scene_plate_render(
    app: Arc<AppState>,
    plate_slot: Arc<PlateSlot>,
    spec: PlateRenderSpec,
) {
    spawn_scene_plate_render_with_title(app, plate_slot, spec, None);
}

/// Variant of [`spawn_scene_plate_render`] accepting an explicit dynamic TV banner title such as
/// `"Moving to <Location>"` for room transitions (`ALPHA-155`). Preserves the B-Tier
/// [`SceneVisualStrategy::FullScreenReference`] pipeline for existing callers and tests.
pub(super) fn spawn_scene_plate_render_with_title(
    app: Arc<AppState>,
    plate_slot: Arc<PlateSlot>,
    spec: PlateRenderSpec,
    custom_title: Option<String>,
) {
    spawn_scene_plate_render_for_strategy(
        app,
        plate_slot,
        spec,
        custom_title,
        SceneVisualStrategy::FullScreenReference,
        None,
    );
}

/// Strategy-aware scene-plate spawner supporting both A-Tier [`SceneVisualStrategy::Composition`]
/// (environment-only background plates, zero character references, deterministic cache key, no
/// SAM3 character scan) and B-Tier [`SceneVisualStrategy::FullScreenReference`] (reference-
/// conditioned multi-character plates with Cast Sheet and background SAM3 scanning).
pub(super) fn spawn_scene_plate_render_for_strategy(
    app: Arc<AppState>,
    plate_slot: Arc<PlateSlot>,
    spec: PlateRenderSpec,
    custom_title: Option<String>,
    strategy: SceneVisualStrategy,
    background: Option<BackgroundPlateOptions>,
) {
    let generator = app.image_generator();
    if !generator.generates() {
        app.record_line(format!(
            "NARRATIVE scene_plate_skipped kind={} strategy={} reason=disabled",
            spec.kind,
            strategy.key()
        ));
        return;
    }

    let media_dir = media_directory(app.playground().files());
    let limits = generator.backend_limits();
    let base = if strategy.is_composition() {
        None
    } else {
        spec.continuity_base
            .filter(|candidate| is_existing_media_picture(&media_dir, candidate))
    };
    let ref_room = limits
        .maximum_pictures
        .saturating_sub(usize::from(base.is_some()));

    let atlas_snapshot = app.narrative().atlas_snapshot();
    let PlateReferencePlan {
        cast_sources,
        use_cast_sheet,
        fallback_attached_refs,
        fallback_dropped_refs,
        run_sam3_scan,
    } = resolve_plate_reference_plan(
        strategy,
        &media_dir,
        atlas_snapshot.as_ref(),
        &spec.heroes,
        &spec.scene_npcs,
        ref_room,
    );

    let background_cache_key = background.as_ref().map(|opts| opts.cache_key.clone());
    let pov_label = background
        .as_ref()
        .and_then(|opts| opts.pov_id.as_deref())
        .unwrap_or("-");
    let style_anchor_present = background
        .as_ref()
        .and_then(|opts| opts.style_anchor.as_deref())
        .is_some_and(|text| !text.trim().is_empty());

    let prior_banner = plate_slot.active_indicator_text();
    let my_generation = plate_slot.generation.fetch_add(1, Ordering::SeqCst) + 1;
    let media_name = next_plate_media_name(&app, &spec.place_id, spec.kind);
    let kind = spec.kind;
    let title_indicator = spec.title_indicator;
    let banner_title = custom_title
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| title_indicator.to_owned());
    let place_id = spec.place_id;
    let turn_number = spec.turn_number;
    let location = spec.location;
    let prompt = spec.prompt;
    let heroes = spec.heroes;
    let scene_npcs = spec.scene_npcs;
    plate_slot.set_indicator(title_indicator, banner_title.clone());
    plate_slot.set_in_flight_location(location.clone());
    plate_slot.set_in_flight_background_key(background_cache_key.clone());

    let planned_count = if use_cast_sheet {
        1
    } else {
        fallback_attached_refs.len()
    };
    let planned_left_out = if use_cast_sheet {
        0
    } else {
        fallback_dropped_refs.len()
    };
    app.record_line(format!(
        "NARRATIVE scene_plate_request kind={kind} strategy={} media={media_name} base={} \
         count={} left_out={} cast_sheet={use_cast_sheet} cast_members={} pov={pov_label} \
         style_anchor={style_anchor_present} cache_key={} generation={my_generation}",
        strategy.key(),
        base.as_deref().unwrap_or("-"),
        planned_count,
        planned_left_out,
        cast_sources.len(),
        background_cache_key.as_deref().unwrap_or("-")
    ));

    let task_app = Arc::clone(&app);
    let task_slot = Arc::clone(&plate_slot);
    let handle = tokio::spawn(async move {
        set_plate_indicator_if_idle_or_replacing(&task_app, &banner_title, prior_banner.as_deref())
            .await;
        task_app.record_line_and_echo(format!(
            "NARRATIVE scene_painting kind={kind} location={location:?} banner={banner_title:?} \
             generation={my_generation}"
        ));

        let (attached_refs, dropped_refs, sheet_pick, used_cast_sheet, effective_prompt) =
            if use_cast_sheet {
                let sheet_dir = media_dir.clone();
                let sheet_sources = cast_sources.clone();
                let resolved_shot = camera_shot_from_prompt(&prompt);
                let sheet_options = cast_sheet_options_for_shot(resolved_shot);
                let built_sheet = tokio::task::spawn_blocking(move || {
                    ensure_cast_contact_sheet(&sheet_dir, &sheet_sources, sheet_options)
                })
                .await;
                match built_sheet {
                    Ok(Ok(prepared)) => {
                        task_app.record_line(format!(
                            "NARRATIVE cast_sheet_ready media={} count={} cached={} skipped={}",
                            prepared.filename,
                            prepared.count,
                            prepared.cached,
                            prepared.skipped_count
                        ));
                        let prompt_with_direction = if prompt.contains(CAST_SHEET_CLOSING_GUARD)
                            || prompt.contains(CAST_SHEET_REFERENCE_DIRECTION)
                        {
                            prompt
                        } else {
                            let room = MAXIMUM_SCENE_PROMPT_CHARS
                                .saturating_sub(CAST_SHEET_REFERENCE_DIRECTION.chars().count())
                                .saturating_sub(1);
                            format!(
                                "{} {CAST_SHEET_REFERENCE_DIRECTION}",
                                truncate_at_word_boundary(&prompt, room)
                            )
                        };
                        (
                            vec![prepared.filename],
                            Vec::new(),
                            Some(SheetPick::Whole),
                            true,
                            prompt_with_direction,
                        )
                    }
                    Ok(Err(reason)) => {
                        task_app
                            .record_line(format!("NARRATIVE cast_sheet_fallback reason={reason}"));
                        (
                            fallback_attached_refs,
                            fallback_dropped_refs,
                            None,
                            false,
                            prompt,
                        )
                    }
                    Err(_) => {
                        task_app.record_line(
                            "NARRATIVE cast_sheet_fallback reason=task_join".to_owned(),
                        );
                        (
                            fallback_attached_refs,
                            fallback_dropped_refs,
                            None,
                            false,
                            prompt,
                        )
                    }
                }
            } else {
                (
                    fallback_attached_refs,
                    fallback_dropped_refs,
                    None,
                    false,
                    prompt,
                )
            };

        let lua_avoid_terms = if strategy.is_composition() {
            let policy_input = df_roleplay_script::PromptPolicyInput {
                location_id: place_id.clone(),
                location_name: location.clone(),
                ..df_roleplay_script::PromptPolicyInput::default()
            };
            task_app
                .narrative()
                .lua_runtime()
                .eval_prompt_policy(Some(task_app.as_ref()), &policy_input)
                .map(|policy| policy.scene_plate_avoid_terms)
                .filter(|terms| !terms.is_empty())
        } else {
            None
        };
        let avoid = house_avoid_terms_for_strategy_with_lua(
            used_cast_sheet,
            strategy,
            lua_avoid_terms.as_deref(),
        );
        let built = ImageRequest::new(
            &effective_prompt,
            &media_name,
            Some(Purpose::Plate),
            Some(native_plate_aspect()),
        )
        .and_then(|request| match &base {
            Some(base_file) => request.editing(base_file),
            None => Ok(request),
        })
        .and_then(|request| request.following(&attached_refs))
        .map(|request| {
            request
                .showing_sheets(sheet_pick)
                .avoiding(&avoid)
                .leaving_out(&dropped_refs)
        });

        let request = match built {
            Ok(request) => request,
            Err(error) => {
                task_app.record_line_and_echo(format!(
                    "NARRATIVE scene_plate_failed kind={kind} reason={}",
                    error.key()
                ));
                task_slot.clear_indicator_if_generation(my_generation);
                clear_plate_indicator_if_matching(&task_app, &banner_title).await;
                return;
            }
        };

        let started = match generator.start(&task_app, request).await {
            Ok(started) => started,
            Err(error) => {
                task_app.record_line_and_echo(format!(
                    "NARRATIVE scene_plate_failed kind={kind} reason={}",
                    error.key()
                ));
                task_slot.clear_indicator_if_generation(my_generation);
                clear_plate_indicator_if_matching(&task_app, &banner_title).await;
                return;
            }
        };
        let job_id = started.view.job;
        if !task_slot.record_in_flight_job(my_generation, job_id, Arc::downgrade(&generator)) {
            task_slot.clear_indicator_if_generation(my_generation);
            clear_plate_indicator_if_matching(&task_app, &banner_title).await;
            return;
        }

        let outcome = tokio::time::timeout(SCENE_PLATE_TIMEOUT, started.finished).await;
        task_slot.clear_in_flight_job(my_generation);
        match outcome {
            Ok(Ok(Ok(JobView {
                state: JobState::Stored { provenance, .. },
                ..
            }))) => {
                if task_slot.current_generation() != my_generation {
                    task_app.record_line_and_echo(format!(
                        "NARRATIVE plate_discarded kind={kind} media={} generation={my_generation}",
                        provenance.media_file
                    ));
                    task_slot.clear_indicator_if_generation(my_generation);
                    clear_plate_indicator_if_matching(&task_app, &banner_title).await;
                    return;
                }
                let preserve_speaking = task_slot.has_active_speech();
                let mut changes = quiet_anchored_bubbles_changes_with_policy(
                    &task_app,
                    &[],
                    &[],
                    preserve_speaking,
                );
                changes.push(SceneChange::Image {
                    slot: ImageSlot::TvBackdrop,
                    media: provenance.media_file.clone(),
                    caption: None,
                    rotation_degrees: 0,
                    slide: None,
                    layout: None,
                    plate: PlateKind::Room,
                });
                match crate::playground::apply_scene_changes(&task_app, changes).await {
                    Ok(_) => {
                        if !task_slot.record_ready_with_key(
                            my_generation,
                            location.clone(),
                            provenance.media_file.clone(),
                            background_cache_key.clone(),
                        ) {
                            task_app.record_line_and_echo(format!(
                                "NARRATIVE plate_discarded kind={kind} media={} \
                                 generation={my_generation}",
                                provenance.media_file
                            ));
                        } else {
                            if !place_id.is_empty() {
                                let _ = task_app.narrative().with_atlas_mut(|atlas| {
                                    atlas.record_plate(
                                        &place_id,
                                        &provenance.media_file,
                                        false,
                                        turn_number,
                                    )
                                });
                            }
                            if let Some(mut checkpoint) =
                                crate::seat::live_state::load_checkpoint(&task_app)
                                && checkpoint.in_play
                            {
                                checkpoint.active_plate_media = Some(provenance.media_file.clone());
                                checkpoint.world_atlas = task_app.narrative().atlas_snapshot();
                                crate::seat::live_state::save_checkpoint(&task_app, &checkpoint);
                            }
                            task_app.record_line_and_echo(format!(
                                "NARRATIVE scene_plate_ready kind={kind} strategy={} media={} \
                                 count={} location={location:?} generation={my_generation}",
                                strategy.key(),
                                provenance.media_file,
                                attached_refs.len()
                            ));
                            if run_sam3_scan {
                                spawn_sam3_background_scan(
                                    Arc::clone(&task_app),
                                    Arc::clone(&task_slot),
                                    my_generation,
                                    place_id,
                                    provenance.media_file,
                                    heroes,
                                    scene_npcs,
                                );
                            }
                        }
                    }
                    Err(error) => {
                        task_app.record_line_and_echo(format!(
                            "NARRATIVE scene_plate_failed kind={kind} reason=apply_{}",
                            error.status.as_u16()
                        ));
                    }
                }
            }
            Ok(Ok(Ok(JobView {
                state: JobState::Failed { error, .. },
                ..
            }))) => {
                task_app.record_line_and_echo(format!(
                    "NARRATIVE scene_plate_failed kind={kind} reason={}",
                    error.key()
                ));
            }
            Ok(Ok(Err(error))) => {
                task_app.record_line_and_echo(format!(
                    "NARRATIVE scene_plate_failed kind={kind} reason={}",
                    error.key()
                ));
            }
            Ok(Ok(Ok(JobView {
                state: JobState::Running,
                ..
            })))
            | Ok(Err(_)) => {
                task_app.record_line_and_echo(format!(
                    "NARRATIVE scene_plate_failed kind={kind} reason=stopped"
                ));
            }
            Err(_) => {
                generator.cancel(job_id);
                task_app.record_line_and_echo(format!(
                    "NARRATIVE scene_plate_failed kind={kind} reason=timeout"
                ));
            }
        }
        task_slot.clear_indicator_if_generation(my_generation);
        clear_plate_indicator_if_matching(&task_app, &banner_title).await;
    });

    if plate_slot.replace_render_task(my_generation, handle) {
        app.record_line(format!(
            "NARRATIVE plate_cancelled kind={kind} superseded_by={my_generation}"
        ));
    }
}

/// Safe unique media stem (`inset-<sid>-<place>-<epoch>-<ord>`) for one fast `1:1` living
/// storyboard beat inset panel (`ImageGenerator::start` stores it as `<stem>.png`).
pub(super) fn next_inset_media_name(app: &AppState, place_id: &str) -> String {
    let ordinal = NEXT_PLATE_ORDINAL.fetch_add(1, Ordering::Relaxed);
    let epoch_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs());
    let sid = app
        .session_tag()
        .filter(|tag| {
            !tag.is_empty()
                && tag
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || ch == '-')
        })
        .unwrap_or("session");
    let slug = crate::world::atlas::plate_place_slug(place_id);
    format!("inset-{sid}-{slug}-{epoch_secs}-{ordinal}")
}

fn push_unique_inset_ref(refs: &mut Vec<String>, media_dir: &Path, file: &str) {
    if refs.len() < MAXIMUM_BEAT_INSET_REFS
        && is_existing_media_picture(media_dir, file)
        && !refs.iter().any(|existing| existing == file)
    {
        refs.push(file.to_owned());
    }
}

/// Selects at most [`MAXIMUM_BEAT_INSET_REFS`] (`1–2`) focal character/NPC reference pictures for
/// a beat inset panel (0 refs for pure prop `DetailInsert` with no named speaker) so beat insets
/// stay fast, sharp, and never require a full party Cast Sheet.
pub(super) fn select_beat_inset_refs(
    media_dir: &Path,
    atlas: Option<&crate::world::atlas::WorldAtlas>,
    camera_shot: CameraShot,
    heroes: &[SeatedHeroVisual],
    scene_npcs: &[SceneNpc],
    actor_seat: Option<u64>,
    speaker_name: Option<&str>,
) -> Vec<String> {
    let mut refs = Vec::with_capacity(MAXIMUM_BEAT_INSET_REFS);

    if let Some(speaker) = speaker_name.map(str::trim).filter(|name| !name.is_empty()) {
        if let Some(portrait) = atlas.and_then(|world| world.npc_portrait(speaker)) {
            push_unique_inset_ref(&mut refs, media_dir, portrait);
        }
        if let Some(hero) = heroes
            .iter()
            .find(|hero| hero.display_name.eq_ignore_ascii_case(speaker))
            && let Some(picture) = hero.reference_picture.as_deref()
        {
            push_unique_inset_ref(&mut refs, media_dir, picture);
        }
    }

    if camera_shot == CameraShot::DetailInsert {
        return refs;
    }

    if let Some(seat) = actor_seat
        && let Some(actor) = heroes.iter().find(|hero| hero.seat == Some(seat))
        && let Some(picture) = actor.reference_picture.as_deref()
    {
        push_unique_inset_ref(&mut refs, media_dir, picture);
    }

    if refs.is_empty()
        && let Some(first_hero) = heroes
            .iter()
            .find_map(|hero| hero.reference_picture.as_deref())
    {
        push_unique_inset_ref(&mut refs, media_dir, first_hero);
    }

    if refs.len() < MAXIMUM_BEAT_INSET_REFS
        && matches!(camera_shot, CameraShot::TwoShot)
        && let Some(world) = atlas
    {
        for npc in scene_npcs {
            if let Some(portrait) = world.npc_portrait(&npc.name) {
                push_unique_inset_ref(&mut refs, media_dir, portrait);
            }
            if refs.len() >= MAXIMUM_BEAT_INSET_REFS {
                break;
            }
        }
    }

    refs
}

/// Structured inputs for [`build_beat_inset_prompt`].
pub(super) struct BeatInsetPromptInput<'a> {
    pub(super) location: &'a str,
    pub(super) visual_beat: &'a str,
    pub(super) camera_shot: CameraShot,
    pub(super) blueprint: Option<&'a RoomBlueprint>,
    pub(super) world_clock: Option<&'a WorldClock>,
    pub(super) focal_hero: Option<&'a SeatedHeroVisual>,
    pub(super) focal_npc: Option<&'a SceneNpc>,
}

/// Builds a concise, tightly framed `1:1` cinematic beat inset prompt focused strictly on the
/// beat's subject (speaker close-up, clue prop, or action clash) while matching the current room's
/// lighting and palette. Never embeds proper names or readable text.
pub(super) fn build_beat_inset_prompt(input: BeatInsetPromptInput<'_>) -> String {
    let style = BriefStyle::default();
    let place = input.location.trim();
    let beat = truncate_at_word_boundary(input.visual_beat.trim(), MAXIMUM_VISUAL_BEAT_CHARS);
    let mut parts = vec![format!(
        "Tight 1:1 cinematic beat inset close-up panel. Camera & framing: {}. {} {place}.",
        input.camera_shot.lens_spec(),
        style.direction
    )];
    if let Some(clock) = input.world_clock {
        parts.push(clock.plate_time_weather_line());
    }
    if !beat.is_empty() {
        let end = if beat.ends_with('.') { "" } else { "." };
        parts.push(format!("Focused subject & beat: {beat}{end}"));
    }
    let mut subjects = Vec::new();
    if let Some(npc) = input.focal_npc {
        let look = npc_look_with_profile(
            &npc.look,
            Some(npc.voice_gender.key()),
            Some(npc.voice_age.key()),
        );
        subjects.push(truncate_at_word_boundary(&look, MAXIMUM_HERO_INLINE_CHARS));
    }
    if let Some(hero) = input.focal_hero {
        let desc = truncate_at_word_boundary(hero.description.trim(), MAXIMUM_HERO_INLINE_CHARS);
        if !desc.is_empty() {
            subjects.push(format!("a person ({desc})"));
        }
    }
    if !subjects.is_empty() {
        parts.push(format!("Focal figure(s): {}.", subjects.join("; ")));
    }
    if let Some(bp) = input.blueprint {
        let mut mood_bits = Vec::new();
        if !bp.lighting.trim().is_empty() {
            mood_bits.push(format!("Lighting: {}", bp.lighting.trim()));
        }
        if !bp.palette.trim().is_empty() {
            mood_bits.push(format!("Tones: {}", bp.palette.trim()));
        }
        if !mood_bits.is_empty() {
            parts.push(format!("{}.", mood_bits.join("; ")));
        }
    }
    parts.push(format!(
        "Single continuous close-up frame matching the room's natural lighting—never a collage, \
         border, or split panel. {} {HOUSE_PHOTOREALISM_CLOSING}",
        style.writing
    ));
    truncate_at_word_boundary(&parts.join(" "), MAXIMUM_SCENE_PROMPT_CHARS)
}

/// Extracts a concise single-sentence caption pill for a beat inset panel.
pub(super) fn concise_inset_caption(visual_beat: &str, narration: &str) -> Option<String> {
    let source = if !visual_beat.trim().is_empty() {
        visual_beat.trim()
    } else {
        narration.trim()
    };
    if source.is_empty() {
        return None;
    }
    let first_sentence = source
        .split(['.', '!', '?'])
        .next()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .unwrap_or(source);
    let clean = truncate_at_word_boundary(first_sentence, MAXIMUM_INSET_CAPTION_CHARS);
    (!clean.is_empty()).then_some(clean)
}

/// Parameters for spawning one fast `1:1` living-storyboard beat inset render job.
pub(super) struct BeatInsetRenderSpec {
    pub(super) place_id: String,
    pub(super) location: String,
    pub(super) camera_shot: CameraShot,
    pub(super) prompt: String,
    pub(super) caption: Option<String>,
    pub(super) speaker: Option<String>,
    pub(super) attached_refs: Vec<String>,
}

/// Spawns a bounded, session-owned task that renders a fast `1:1` beat inset panel metered 100%
/// through `ImageGenerator::start(...)`, appends it to the room's 3-panel FIFO storyboard strip,
/// persists it to `live-state.json`, and emits `SceneChange::Storyboard` to the TV.
///
/// Uses `PlateSlot::beat_task` independently from `PlateSlot::render_task` so a beat inset never
/// aborts an in-flight Room Anchor render and never disrupts SAM3 speaker bubbles on the anchor.
pub(super) fn spawn_beat_inset_render(
    app: Arc<AppState>,
    plate_slot: Arc<PlateSlot>,
    spec: BeatInsetRenderSpec,
) {
    let generator = app.image_generator();
    if !generator.generates() {
        app.record_line("NARRATIVE beat_inset_skipped reason=disabled".to_owned());
        return;
    }

    let media_dir = media_directory(app.playground().files());
    let attached_refs: Vec<String> = spec
        .attached_refs
        .into_iter()
        .filter(|file| is_existing_media_picture(&media_dir, file))
        .take(MAXIMUM_BEAT_INSET_REFS)
        .collect();
    let my_generation = plate_slot.beat_generation.fetch_add(1, Ordering::SeqCst) + 1;
    let media_name = next_inset_media_name(&app, &spec.place_id);
    let shot_key = spec.camera_shot.key();
    let location = spec.location;
    let prompt = spec.prompt;
    let caption = spec.caption;
    let speaker = spec.speaker;

    app.record_line(format!(
        "NARRATIVE beat_inset_request media={media_name} shot={shot_key} refs={} \
         generation={my_generation}",
        attached_refs.len()
    ));

    let task_app = Arc::clone(&app);
    let task_slot = Arc::clone(&plate_slot);
    let handle = tokio::spawn(async move {
        let avoid = house_avoid_terms(false);
        let sheet_pick = (!attached_refs.is_empty()).then_some(SheetPick::Front);
        let built = ImageRequest::new(
            &prompt,
            &media_name,
            Some(Purpose::Plate),
            Some(square_inset_aspect()),
        )
        .and_then(|request| request.following(&attached_refs))
        .map(|request| request.showing_sheets(sheet_pick).avoiding(&avoid));

        let request = match built {
            Ok(request) => request,
            Err(error) => {
                task_app.record_line_and_echo(format!(
                    "NARRATIVE beat_inset_failed shot={shot_key} reason={}",
                    error.key()
                ));
                return;
            }
        };

        let started = match generator.start(&task_app, request).await {
            Ok(started) => started,
            Err(error) => {
                task_app.record_line_and_echo(format!(
                    "NARRATIVE beat_inset_failed shot={shot_key} reason={}",
                    error.key()
                ));
                return;
            }
        };
        let job_id = started.view.job;
        if !task_slot.record_beat_in_flight_job(my_generation, job_id, Arc::downgrade(&generator)) {
            return;
        }

        let outcome = tokio::time::timeout(BEAT_INSET_TIMEOUT, started.finished).await;
        task_slot.clear_beat_in_flight_job(my_generation);
        match outcome {
            Ok(Ok(Ok(JobView {
                state: JobState::Stored { provenance, .. },
                ..
            }))) => {
                let stale_room = task_slot.active_location().is_some_and(|shown| {
                    !clean_phrase(&shown).eq_ignore_ascii_case(&clean_phrase(&location))
                });
                if task_slot.current_beat_generation() != my_generation || stale_room {
                    task_app.record_line_and_echo(format!(
                        "NARRATIVE inset_discarded media={} shot={shot_key} \
                         generation={my_generation} stale_room={stale_room}",
                        provenance.media_file
                    ));
                    return;
                }
                let inset = StoryboardInset {
                    id: task_app.narrative().next_storyboard_inset_id(),
                    media: provenance.media_file.clone(),
                    caption,
                    speaker,
                    shot: Some(shot_key.to_owned()),
                };
                let board = task_app.narrative().push_storyboard_inset(inset);
                let _ = crate::narrative::sync_storyboard_to_tv(&task_app).await;
                if let Some(checkpoint) = crate::seat::live_state::load_checkpoint(&task_app)
                    && checkpoint.in_play
                {
                    crate::seat::live_state::save_checkpoint(&task_app, &checkpoint);
                }
                task_app.record_line_and_echo(format!(
                    "NARRATIVE beat_inset_ready media={} shot={shot_key} refs={} insets={}",
                    provenance.media_file,
                    attached_refs.len(),
                    board.insets.len()
                ));
            }
            Ok(Ok(Ok(JobView {
                state: JobState::Failed { error, .. },
                ..
            }))) => {
                task_app.record_line_and_echo(format!(
                    "NARRATIVE beat_inset_failed shot={shot_key} reason={}",
                    error.key()
                ));
            }
            Ok(Ok(Err(error))) => {
                task_app.record_line_and_echo(format!(
                    "NARRATIVE beat_inset_failed shot={shot_key} reason={}",
                    error.key()
                ));
            }
            Ok(Ok(Ok(JobView {
                state: JobState::Running,
                ..
            })))
            | Ok(Err(_)) => {
                task_app.record_line_and_echo(format!(
                    "NARRATIVE beat_inset_failed shot={shot_key} reason=stopped"
                ));
            }
            Err(_) => {
                generator.cancel(job_id);
                task_app.record_line_and_echo(format!(
                    "NARRATIVE beat_inset_failed shot={shot_key} reason=timeout"
                ));
            }
        }
    });

    if plate_slot.replace_beat_task(my_generation, handle) {
        app.record_line(format!(
            "NARRATIVE beat_inset_cancelled shot={shot_key} superseded_by={my_generation}"
        ));
    }
}

/// Builds a plain safe filename (`npc-portrait-<session_tag>-<npc_slug>`) for a cached NPC
/// headshot portrait (`ALPHA-113`).
pub(super) fn npc_portrait_media_name(app: &AppState, npc_slug: &str) -> String {
    let raw_tag = app
        .session_tag()
        .filter(|tag| {
            !tag.is_empty()
                && tag
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || ch == '-')
        })
        .unwrap_or("session");
    let tag: String = raw_tag.chars().take(24).collect();
    let clean_slug: String = npc_slug
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() {
                ch.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .take(32)
        .collect::<String>()
        .trim_matches('-')
        .to_owned();
    let slug_part = if clean_slug.is_empty() {
        "npc"
    } else {
        clean_slug.as_str()
    };
    format!("npc-portrait-{tag}-{slug_part}")
}

/// Builds a concise photorealistic 35mm live-action headshot prompt for an NPC using DungeonFlux's
/// house style, gender/age presentation, and Stripe AUP PG-13 safety (`ALPHA-113`, `ALPHA-124`).
/// Never embeds the NPC's proper name so zero signage or nameplates appear in the image.
pub(super) fn build_npc_portrait_prompt(npc: &SceneNpc) -> String {
    let style = BriefStyle::default();
    let subject = npc_look_with_profile(
        &npc.look,
        Some(npc.voice_gender.key()),
        Some(npc.voice_age.key()),
    );
    let prompt = format!(
        "Photorealistic live-action 35mm film headshot portrait of {subject}, \
         head-and-shoulders framing at eye level on an 85mm portrait lens at f/2.0 with soft \
         warm background falloff. Natural expression, authentic worn period clothing, zero \
         readable text, signs, or labels. {} {HOUSE_PHOTOREALISM_CLOSING}",
        style.writing
    );
    truncate_chars(&prompt, MAXIMUM_SCENE_PROMPT_CHARS)
}

/// Spawns bounded, non-blocking, 100% metered background portrait jobs for named NPCs in `npcs`
/// that do not yet have a cached portrait in [`crate::world::atlas::WorldAtlas`] (`ALPHA-113`).
///
/// Caps new jobs at [`MAXIMUM_NPC_PORTRAITS_PER_TURN`] per turn and deduplicates by canonical NPC
/// slug in `plate_slot` so an NPC is never generated twice in one session. Returns the number of
/// background portrait tasks spawned.
pub(super) fn spawn_missing_npc_portraits(
    app: Arc<AppState>,
    plate_slot: Arc<PlateSlot>,
    npcs: &[SceneNpc],
) -> usize {
    let generator = app.image_generator();
    if !generator.generates() {
        return 0;
    }
    let atlas = app.narrative().atlas_snapshot();
    let mut spawned = 0_usize;

    for npc in npcs {
        if spawned >= MAXIMUM_NPC_PORTRAITS_PER_TURN {
            break;
        }
        let npc_name = npc.name.trim();
        if npc_name.is_empty() {
            continue;
        }
        let Some(slug) = Speech::npc_voice_slug(npc_name) else {
            continue;
        };
        if atlas
            .as_ref()
            .and_then(|world| world.npc_portrait(npc_name))
            .is_some()
        {
            continue;
        }
        if !plate_slot.claim_npc_portrait(&slug) {
            continue;
        }

        let media_name = npc_portrait_media_name(&app, &slug);
        let prompt = build_npc_portrait_prompt(npc);
        let task_app = Arc::clone(&app);
        let owned_name = npc_name.to_owned();
        let owned_slug = slug.clone();

        app.record_line(format!(
            "NARRATIVE npc_portrait_request npc={owned_slug} media={media_name} gender={} age={}",
            npc.voice_gender.key(),
            npc.voice_age.key()
        ));

        let handle = tokio::spawn(async move {
            let avoid = house_avoid_terms(false);
            let request = match ImageRequest::new(
                &prompt,
                &media_name,
                Some(Purpose::Portrait),
                Some(Aspect::PORTRAIT),
            ) {
                Ok(req) => req.avoiding(&avoid),
                Err(error) => {
                    task_app.record_line(format!(
                        "NARRATIVE npc_portrait_skipped npc={owned_slug} reason={}",
                        error.key()
                    ));
                    return;
                }
            };

            let started = match task_app.image_generator().start(&task_app, request).await {
                Ok(started) => started,
                Err(error) => {
                    task_app.record_line(format!(
                        "NARRATIVE npc_portrait_skipped npc={owned_slug} reason={}",
                        error.key()
                    ));
                    return;
                }
            };

            match tokio::time::timeout(NPC_PORTRAIT_TIMEOUT, started.finished).await {
                Ok(Ok(Ok(JobView {
                    state: JobState::Stored { provenance, .. },
                    ..
                }))) => {
                    let media_file = provenance.media_file;
                    let _ = task_app.narrative().with_atlas_mut(|world| {
                        world.set_npc_portrait(&owned_name, media_file.clone())
                    });
                    if let Some(mut checkpoint) =
                        crate::seat::live_state::load_checkpoint(&task_app)
                        && checkpoint.in_play
                    {
                        for entry in &mut checkpoint.scene_npcs {
                            let same = entry.name.eq_ignore_ascii_case(&owned_name)
                                || Speech::npc_voice_slug(&entry.name).as_deref()
                                    == Some(owned_slug.as_str());
                            if same {
                                entry.portrait_media = Some(media_file.clone());
                            }
                        }
                        checkpoint.world_atlas = task_app.narrative().atlas_snapshot();
                        crate::seat::live_state::save_checkpoint(&task_app, &checkpoint);
                    }
                    task_app.announce_change();
                    task_app.record_line_and_echo(format!(
                        "NARRATIVE npc_portrait_ready npc={owned_slug} media={media_file}"
                    ));
                }
                Ok(Ok(Ok(JobView {
                    state: JobState::Failed { error, .. },
                    ..
                }))) => {
                    task_app.record_line(format!(
                        "NARRATIVE npc_portrait_skipped npc={owned_slug} reason={}",
                        error.key()
                    ));
                }
                Ok(Ok(Err(error))) => {
                    task_app.record_line(format!(
                        "NARRATIVE npc_portrait_skipped npc={owned_slug} reason={}",
                        error.key()
                    ));
                }
                Ok(Ok(Ok(JobView {
                    state: JobState::Running,
                    ..
                })))
                | Ok(Err(_)) => {
                    task_app.record_line(format!(
                        "NARRATIVE npc_portrait_skipped npc={owned_slug} reason=stopped"
                    ));
                }
                Err(_) => {
                    task_app.record_line(format!(
                        "NARRATIVE npc_portrait_skipped npc={owned_slug} reason=timeout"
                    ));
                }
            }
        });
        plate_slot.track_portrait_task(handle);
        spawned += 1;
    }

    spawned
}

/// Checks whether background SAM3 scanning is enabled (`DF_SCENE_SAM3_ENABLED`, default `true`)
/// and a SAM3 scan backend (`fal`, `forge`, or dev `fixture`) is configured in the environment.
pub(super) fn is_sam_scan_configured() -> bool {
    if !ScenePlatePolicy::from_environment().sam3_enabled {
        return false;
    }
    match crate::environment::text(SCAN_BACKEND_VARIABLE).as_deref() {
        None | Some("fal") => crate::credentials::key(ProviderCapability::Image).is_some(),
        Some("forge") => crate::forge::client_from_environment().is_ok(),
        #[cfg(feature = "dev-surfaces")]
        Some(backend)
            if backend == crate::fixture_host::BACKEND_NAME
                && crate::fixture_host::installed().is_some() =>
        {
            true
        }
        Some(_) => false,
    }
}

/// Spawns a non-blocking SAM3 scan of `media_file` (plus optional character identification when
/// `app.text()` and candidate cast exist) and attaches the resulting `SceneLayout` to the TV
/// backdrop so speaking NPCs receive TV highlight callouts (`ALPHA-040`, `ALPHA-057`).
fn spawn_sam3_background_scan(
    app: Arc<AppState>,
    plate_slot: Arc<PlateSlot>,
    generation: u64,
    place_id: String,
    media_file: String,
    heroes: Vec<SeatedHeroVisual>,
    scene_npcs: Vec<SceneNpc>,
) {
    if !is_sam_scan_configured() {
        app.record_line(format!(
            "NARRATIVE sam_scan_skipped media={media_file} reason=not_configured"
        ));
        return;
    }

    let task_app = Arc::clone(&app);
    let task_slot = Arc::clone(&plate_slot);
    let handle = tokio::spawn(async move {
        let files = task_app.playground().files();
        let media_dir = media_directory(files);
        let layouts_dir = files.assets().join(LAYOUT_DIRECTORY);
        let request = LocateRequest {
            picture: media_file.clone(),
            prompt: None,
            masks: None,
        };
        let scanned =
            match scan_picture_metered(&task_app, &media_dir, &layouts_dir, &request).await {
                Ok(scanned) => scanned,
                Err(error) => {
                    task_app.record_line(format!(
                        "NARRATIVE sam_scan_failed media={media_file} error={}",
                        error.key()
                    ));
                    return;
                }
            };
        if task_slot.current_generation() != generation {
            task_app.record_line(format!(
                "NARRATIVE sam_scan_discarded media={media_file} generation={generation}"
            ));
            return;
        }

        let mut layout = scanned.layout;
        if !layout.regions().is_empty()
            && let Some(text) = task_app.text()
        {
            let characters = build_identify_candidates(&task_app, &heroes, &scene_npcs);
            if !characters.is_empty()
                && let Some(identified) = identify_plate_characters(
                    &media_dir,
                    &layouts_dir,
                    &media_file,
                    &text,
                    characters,
                )
                .await
            {
                layout = identified;
            }
        }

        if !task_slot.set_layout(generation, layout.clone()) {
            task_app.record_line(format!(
                "NARRATIVE sam_scan_discarded media={media_file} generation={generation}"
            ));
            return;
        }
        if !place_id.is_empty() {
            let _ = task_app
                .narrative()
                .with_atlas_mut(|atlas| atlas.set_plate_has_layout(&place_id, true));
            if let Some(mut checkpoint) = crate::seat::live_state::load_checkpoint(&task_app)
                && checkpoint.in_play
            {
                checkpoint.world_atlas = task_app.narrative().atlas_snapshot();
                crate::seat::live_state::save_checkpoint(&task_app, &checkpoint);
            }
        }

        let named_ids = layout.names().join(",");
        let named_count = layout.names().len();
        let region_count = layout.regions().len();
        let attach = SceneChange::Image {
            slot: ImageSlot::TvBackdrop,
            media: media_file.clone(),
            caption: None,
            rotation_degrees: 0,
            slide: None,
            layout: Some(layout),
            plate: PlateKind::Room,
        };
        let _ = crate::playground::apply_scene_changes(&task_app, vec![attach]).await;
        task_app.record_line(format!(
            "NARRATIVE sam_scan_ready media={media_file} regions={region_count} \
             named={named_count} named_ids=[{named_ids}]"
        ));
    });
    plate_slot.replace_scan_task(handle);
}

fn is_story_mode_active(app: &AppState) -> bool {
    if let Some(checkpoint) = crate::seat::live_state::load_checkpoint(app)
        && !checkpoint.adventure_mode.trim().is_empty()
    {
        return checkpoint.adventure_mode.eq_ignore_ascii_case("story");
    }
    matches!(
        crate::seat::adventure::mode(app),
        crate::seat::adventure::AdventureMode::Story
            | crate::seat::adventure::AdventureMode::Resume(_)
    )
}

pub(super) fn build_identify_candidates(
    app: &AppState,
    heroes: &[SeatedHeroVisual],
    scene_npcs: &[SceneNpc],
) -> Vec<CharacterRequest> {
    let mut candidates = Vec::new();
    for hero in heroes {
        candidates.push(CharacterRequest {
            name: hero.persona_id.clone(),
            display_name: Some(hero.display_name.clone()),
            description: Some(hero.description.clone()),
            portrait: hero.reference_picture.clone(),
        });
    }
    let media_dir = media_directory(app.playground().files());
    let atlas = app.narrative().atlas_snapshot();
    for npc in scene_npcs {
        let trimmed_name = npc.name.trim();
        let Some(slug) = Speech::npc_voice_slug(trimmed_name) else {
            continue;
        };
        if candidates
            .iter()
            .any(|existing| existing.name.eq_ignore_ascii_case(&slug))
        {
            continue;
        }
        let description = Some(npc_look_with_profile(
            &npc.look,
            Some(npc.voice_gender.key()),
            Some(npc.voice_age.key()),
        ));
        let portrait = atlas
            .as_ref()
            .and_then(|a| a.npc_portrait(trimmed_name))
            .filter(|file| is_existing_media_picture(&media_dir, file))
            .map(str::to_owned);
        candidates.push(CharacterRequest {
            name: slug,
            display_name: Some(trimmed_name.to_owned()),
            description,
            portrait,
        });
    }
    if is_story_mode_active(app)
        && let Some(story) = app.narrative().load_story(app)
    {
        for character in story.characters {
            if character.is_player() {
                continue;
            }
            if candidates
                .iter()
                .any(|existing| existing.name.eq_ignore_ascii_case(&character.id))
            {
                continue;
            }
            let desc = if character.look.trim().is_empty() {
                character.role.clone()
            } else {
                character.look
            };
            candidates.push(CharacterRequest {
                name: character.id,
                display_name: Some(character.name),
                description: Some(desc),
                portrait: None,
            });
        }
    }
    candidates
}

async fn identify_plate_characters(
    media_dir: &Path,
    layouts_dir: &Path,
    picture: &str,
    text: &crate::text::TextRuntime,
    characters: Vec<CharacterRequest>,
) -> Option<SceneLayout> {
    let req = IdentifyRequest {
        picture: picture.to_owned(),
        characters: characters.clone(),
        min_confidence_permille: None,
    };
    let media_prep = media_dir.to_owned();
    let layouts_prep = layouts_dir.to_owned();
    let prepared =
        tokio::task::spawn_blocking(move || prepare_identity(&media_prep, &layouts_prep, &req))
            .await
            .ok()?
            .ok()?;
    let submission = identity_submission(text, &prepared).ok()?;
    let answer = ask_identity(text, &prepared, &submission).await.ok()?;
    let media_store = media_dir.to_owned();
    let layouts_store = layouts_dir.to_owned();
    let picture_owned = picture.to_owned();
    let asked_layout = prepared.layout;
    let min_conf = prepared.min_confidence;
    tokio::task::spawn_blocking(move || {
        store_identification(
            &media_store,
            &layouts_store,
            &picture_owned,
            &asked_layout,
            &answer.found,
            &characters,
            min_conf,
        )
    })
    .await
    .ok()?
    .ok()
    .map(|(layout, _)| layout)
}

async fn set_plate_indicator_if_idle_or_replacing(
    app: &AppState,
    indicator: &str,
    prior_plate_banner: Option<&str>,
) {
    let occupied_by_other = matches!(
        app.playground().snapshot().scene.roleplay,
        Edit::Set(ref card)
            if card.title.as_ref().is_some_and(|title| {
                title.text != PAINTING_SCENE_TITLE
                    && title.text != UPDATING_SCENE_TITLE
                    && prior_plate_banner.is_none_or(|prev| title.text != prev)
            })
    );
    if occupied_by_other {
        return;
    }
    let change = SceneChange::Screen {
        edit: ScreenEdit::RoleplaySet {
            roleplay: RoleplayEdit {
                title: Some(indicator.to_owned()),
                icon: Some(Glyph::Spinner),
                ..RoleplayEdit::default()
            },
        },
    };
    // Best-effort status banner; failure does not block the plate render.
    let _ = crate::playground::apply_scene_changes(app, vec![change]).await;
}

async fn clear_plate_indicator_if_matching(app: &AppState, indicator: &str) {
    let matches_banner = matches!(
        app.playground().snapshot().scene.roleplay,
        Edit::Set(ref card)
            if card
                .title
                .as_ref()
                .is_some_and(|title| title.text == indicator)
    );
    if !matches_banner {
        return;
    }
    let change = SceneChange::Screen {
        edit: ScreenEdit::RoleplaySet {
            roleplay: RoleplayEdit {
                title_remove: true,
                ..RoleplayEdit::default()
            },
        },
    };
    // Best-effort banner clear; failure is non-fatal.
    let _ = crate::playground::apply_scene_changes(app, vec![change]).await;
}

#[cfg(test)]
mod scene_plate_p0_tests {
    use std::collections::BTreeMap;
    use std::path::Path;
    use std::sync::Arc;

    use df_imagery::sheet_view::SheetView;

    use super::{
        CameraShot, RoomPlatePromptInput, TurnPlatePromptInput, build_identify_candidates,
        build_room_plate_prompt_with_context, build_turn_plate_prompt_with_context,
        camera_shot_from_prompt, cast_sheet_options_for_shot,
    };
    use crate::narrative::turn_loop::SceneNpc;
    use crate::persona::story::{Story, story_path, write_story};
    use crate::seat::live_state::{LiveSessionCheckpoint, save_checkpoint};
    use crate::speech::{VoiceAge, VoiceGender};
    use crate::state::AppState;
    use crate::world::atlas::{PartyStaging, RoomBlueprint, RoomState, RoomZone, ScreenPosition};

    fn test_app_state(dir: &Path) -> Arc<AppState> {
        let assets = dir.join("assets");
        let pkg = dir.join("pkg");
        std::fs::create_dir_all(&assets).expect("assets dir");
        std::fs::create_dir_all(&pkg).expect("pkg dir");
        let log = Arc::new(crate::event_log::EventLog::default());
        Arc::new(AppState::new(
            df_table::canvas::Canvas::new(df_table::kind::KindRegistry::default()),
            crate::observe::HostEventSink::new(log, Arc::new(crate::observe::WallClock)),
            None,
            dir.to_path_buf(),
            crate::playground::PlaygroundFiles::new(assets, pkg),
        ))
    }

    #[test]
    fn build_identify_candidates_ignores_stale_story_json_in_free_roam_and_reads_it_in_story_mode()
    {
        let dir = tempfile::tempdir().expect("tempdir");
        let app = test_app_state(dir.path());
        std::fs::create_dir_all(app.seats().directory()).expect("players dir");

        let stale_story: Story = serde_json::from_str(
            r#"{
              "title": "Leftover Story",
              "hook": "Stale hook",
              "truth": "Stale truth",
              "culprit": "stale_merchant",
              "motive": "Debt",
              "scenes": [{
                "id": "opening", "place": "Square", "dressing": [],
                "danger": "Watch", "music": "Calm"
              }],
              "characters": [{
                "id": "stale_merchant",
                "name": "Oswin Tarr",
                "new": true,
                "part": "framer",
                "role": "Harbour merchant",
                "look": "stout merchant in a blue cloak",
                "guidance": {
                  "hooks": [], "threads": [], "must_establish": [], "must_avoid": [],
                  "latitude": "guided"
                },
                "secrets": []
              }],
              "evidence": [],
              "beats": []
            }"#,
        )
        .expect("story json");
        write_story(&story_path(&app), &stale_story).expect("write stale story.json");

        let free_roam_npc = SceneNpc {
            name: "Mera Flint".to_owned(),
            look: "broad-shouldered tavern keeper in a wool apron".to_owned(),
            voice_gender: VoiceGender::Female,
            voice_age: VoiceAge::Adult,
        };

        // Free Roam mode must NOT leak `stale_merchant` from leftover `story.json`.
        let free_roam_cp = LiveSessionCheckpoint {
            in_play: true,
            adventure_mode: "free_roam".to_owned(),
            ..Default::default()
        };
        save_checkpoint(&app, &free_roam_cp);
        let free_roam_candidates =
            build_identify_candidates(&app, &[], std::slice::from_ref(&free_roam_npc));
        assert!(
            free_roam_candidates
                .iter()
                .any(|c| c.display_name.as_deref() == Some("Mera Flint"))
        );
        assert!(
            !free_roam_candidates
                .iter()
                .any(|c| c.name == "stale_merchant"),
            "Free Roam must not leak stale Story Mode NPCs: {free_roam_candidates:?}"
        );

        // Story Mode DOES include `story.json` characters as identify candidates.
        let story_cp = LiveSessionCheckpoint {
            in_play: true,
            adventure_mode: "story".to_owned(),
            ..Default::default()
        };
        save_checkpoint(&app, &story_cp);
        let story_candidates = build_identify_candidates(&app, &[], &[free_roam_npc]);
        assert!(
            story_candidates.iter().any(|c| c.name == "stale_merchant"),
            "Story Mode must still consult story.json: {story_candidates:?}"
        );
    }

    #[test]
    fn camera_shot_from_prompt_matches_every_shot_and_drives_cast_sheet_view() {
        for shot in CameraShot::ALL {
            let prompt = build_turn_plate_prompt_with_context(TurnPlatePromptInput {
                location: "Salt Lantern Pier",
                visual_prompt: "Lantern light glints on wet planks.",
                heroes: &[],
                scene_npcs: &[],
                npc_conditions: &BTreeMap::new(),
                editing_base: false,
                camera_shot: shot,
                world_clock: None,
                cast_sheet_tags: None,
            });
            let resolved = camera_shot_from_prompt(&prompt);
            assert_eq!(resolved, shot);
            let options = cast_sheet_options_for_shot(resolved);
            let expected_view = match shot {
                CameraShot::TwoShot | CameraShot::TightDramatic => SheetView::Front,
                _ => SheetView::ThreeQuarter,
            };
            assert_eq!(options.tile_view, expected_view);
        }
        assert_eq!(
            camera_shot_from_prompt("Custom fallback prompt"),
            CameraShot::MediumEnsemble
        );
    }

    #[test]
    fn build_turn_plate_prompt_includes_present_npc_look_without_portrait_or_condition() {
        let npcs = vec![
            SceneNpc {
                name: "Orrin Pike".to_owned(),
                look: "wiry harbor watchman in a salt-stained oilskin coat".to_owned(),
                voice_gender: VoiceGender::Male,
                voice_age: VoiceAge::Elder,
            },
            SceneNpc {
                name: "Unnamed Shadow".to_owned(),
                look: "   ".to_owned(),
                voice_gender: VoiceGender::Neutral,
                voice_age: VoiceAge::Adult,
            },
        ];
        let prompt = build_turn_plate_prompt_with_context(TurnPlatePromptInput {
            location: "Harbor Watchhouse",
            visual_prompt: "The watchman taps a brass ledger with a gloved finger.",
            heroes: &[],
            scene_npcs: &npcs,
            npc_conditions: &BTreeMap::new(),
            editing_base: false,
            camera_shot: CameraShot::TwoShot,
            world_clock: None,
            cast_sheet_tags: None,
        });
        assert!(
            prompt.contains("elderly man, wiry harbor watchman in a salt-stained oilskin coat"),
            "unblueprinted room prompt must describe present NPC look: {prompt}"
        );
        assert!(
            !prompt.contains("a figure"),
            "blank-look NPC with no condition/tag should not add placeholder text: {prompt}"
        );
    }

    #[test]
    fn build_room_plate_prompt_includes_blueprint_discovered_features() {
        let mut blueprint = RoomBlueprint {
            architecture: "Timber tavern hall with low oak beams.".to_owned(),
            lighting: "Amber hearth glow.".to_owned(),
            palette: "Smoked oak and brass.".to_owned(),
            entry_threshold: "Heavy plank front door.".to_owned(),
            zones: vec![RoomZone {
                id: "stone_hearth".to_owned(),
                name: "Stone Hearth".to_owned(),
                screen_position: ScreenPosition::Left,
                description: "Wide stone fireplace.".to_owned(),
            }],
            discovered_features: Vec::new(),
        };
        assert!(blueprint.append_feature(
            "Hidden brass trapdoor cracked open behind the hearth stones".to_owned()
        ));
        let room_state = RoomState {
            party_staging: PartyStaging::Threshold {
                entrance: "Heavy plank front door.".to_owned(),
            },
            occupants: Vec::new(),
            state_changes: Vec::new(),
        };
        let prompt = build_room_plate_prompt_with_context(
            RoomPlatePromptInput {
                place_name: "Wayfarer's Rest",
                blueprint: &blueprint,
                room_state: &room_state,
                visual_beat: "The party peers behind the warm hearth.",
                heroes: &[],
                npc_conditions: &BTreeMap::new(),
                editing_base: false,
                camera_shot: CameraShot::EstablishingWide,
            },
            None,
            None,
        );
        assert!(
            prompt.contains(
                "Discovered room features: Hidden brass trapdoor cracked open behind the hearth \
                 stones."
            ),
            "room plate prompt must render discovered_features visually: {prompt}"
        );
    }
}

#[cfg(test)]
mod scene_visual_strategy_tests {
    use super::{
        BackgroundPlatePromptInput, COMPOSITION_EMPTY_ENVIRONMENT_DIRECTION, CameraShot,
        HOUSE_EYE_LINE_DIRECTION, HOUSE_POSTURE_DIRECTION, MAXIMUM_SCENE_PROMPT_CHARS,
        SceneVisualStrategy, SeatedHeroVisual, background_plate_cache_key,
        build_composition_background_prompt, house_avoid_terms_for_strategy,
        lighting_band_from_clock, resolve_plate_reference_plan, scene_visual_strategy_from_str,
        should_render_composition_plate,
    };
    use crate::narrative::story_spine::{DayPeriod, WorldClock};
    use crate::world::atlas::{
        PartyStaging, RoomBlueprint, RoomOccupant, RoomState, RoomZone, ScreenPosition,
    };

    #[test]
    fn scene_visual_strategy_defaults_to_composition_and_parses_all_aliases() {
        assert_eq!(
            SceneVisualStrategy::default(),
            SceneVisualStrategy::Composition
        );
        assert_eq!(
            scene_visual_strategy_from_str(None),
            SceneVisualStrategy::Composition
        );
        for raw in ["", "   ", "unknown", "c", "invalid_mode"] {
            assert_eq!(
                scene_visual_strategy_from_str(Some(raw)),
                SceneVisualStrategy::Composition,
                "invalid/blank value {raw:?} must fall back to Composition"
            );
        }
        for raw in ["composition", "Composition", " storybook ", "a", "A"] {
            assert_eq!(
                scene_visual_strategy_from_str(Some(raw)),
                SceneVisualStrategy::Composition,
                "composition alias {raw:?} must resolve to Composition"
            );
        }
        for raw in [
            "full_screen_reference",
            "FULL_SCREEN_REFERENCE",
            "full_screen",
            "fullscreen",
            " reference ",
            "b",
            "B",
        ] {
            assert_eq!(
                scene_visual_strategy_from_str(Some(raw)),
                SceneVisualStrategy::FullScreenReference,
                "full-screen alias {raw:?} must resolve to FullScreenReference"
            );
        }
    }

    #[test]
    fn composition_background_prompt_enforces_empty_environment_and_omits_characters() {
        let blueprint = RoomBlueprint {
            architecture: "Timber tavern hall with low oak beams.".to_owned(),
            lighting: "Amber hearth glow.".to_owned(),
            palette: "Smoked oak and brass.".to_owned(),
            entry_threshold: "Heavy plank front door.".to_owned(),
            zones: vec![RoomZone {
                id: "stone_hearth".to_owned(),
                name: "Stone Hearth".to_owned(),
                screen_position: ScreenPosition::Left,
                description: "Wide stone fireplace.".to_owned(),
            }],
            discovered_features: vec!["Scorched lantern hook above the mantel".to_owned()],
        };
        let room_state = RoomState {
            party_staging: PartyStaging::Threshold {
                entrance: "Heavy plank front door.".to_owned(),
            },
            occupants: vec![RoomOccupant {
                name: "Mera Flint".to_owned(),
                look: "broad-shouldered tavern keeper in a wool apron".to_owned(),
                voice_gender: Some("female".to_owned()),
                voice_age: Some("adult".to_owned()),
                portrait_media: None,
                zone_id: "stone_hearth".to_owned(),
                activity: "polishing pewter mugs".to_owned(),
            }],
            state_changes: vec!["Overturned ale barrel near the cellar stairs".to_owned()],
        };
        let clock = WorldClock {
            day: 2,
            hour: 19,
            minute: 15,
            period: DayPeriod::Dusk,
            weather: "steady rain".to_owned(),
        };

        let prompt = build_composition_background_prompt(BackgroundPlatePromptInput {
            location: "Wayfarer's Rest",
            atmosphere: "Warm smoke curls beneath the rafters as rain taps the shuttered glass.",
            blueprint: Some(&blueprint),
            room_state: Some(&room_state),
            camera_shot: CameraShot::EstablishingWide,
            world_clock: Some(&clock),
            pov_id: Some("hearth_corner"),
            style_anchor: Some("warm chiaroscuro candlelight"),
        });

        assert!(prompt.chars().count() <= MAXIMUM_SCENE_PROMPT_CHARS);
        assert!(
            prompt.contains(COMPOSITION_EMPTY_ENVIRONMENT_DIRECTION),
            "composition prompt must include explicit empty-environment directive: {prompt}"
        );
        assert!(prompt.contains("Strictly NO people, NO heroes, NO NPCs"));
        assert!(prompt.contains("staged character cutouts"));
        assert!(prompt.contains("Camera POV: hearth_corner."));
        assert!(prompt.contains("Visual style anchor: warm chiaroscuro candlelight."));
        assert!(prompt.contains("Architecture: Timber tavern hall with low oak beams."));
        assert!(prompt.contains("Overturned ale barrel near the cellar stairs"));
        assert!(
            !prompt.contains("Mera Flint")
                && !prompt.contains("wool apron")
                && !prompt.contains("Room occupants:")
                && !prompt.contains("People in the scene:")
                && !prompt.contains("Party staging:")
                && !prompt.contains(HOUSE_EYE_LINE_DIRECTION)
                && !prompt.contains(HOUSE_POSTURE_DIRECTION),
            "composition prompt must omit all characters and character staging directives: {prompt}"
        );
    }

    #[test]
    fn background_plate_cache_key_and_trigger_skip_redundant_dialogue_renders() {
        let clock_morning = WorldClock::default();
        let clock_dusk = WorldClock {
            day: 1,
            hour: 19,
            minute: 0,
            period: DayPeriod::Dusk,
            weather: "cool morning mist".to_owned(),
        };
        let band_morning = lighting_band_from_clock(Some(&clock_morning));
        let band_dusk = lighting_band_from_clock(Some(&clock_dusk));

        let key_a = background_plate_cache_key(
            "Wayfarer's Rest",
            Some("Hearth Corner"),
            Some(&band_morning),
        );
        let key_b = background_plate_cache_key(
            "  wayfarer's   rest  ",
            Some("hearth_corner"),
            Some(&band_morning),
        );
        assert_eq!(key_a, key_b, "cache key must be deterministic");

        let key_other_pov =
            background_plate_cache_key("Wayfarer's Rest", Some("Bar Counter"), Some(&band_morning));
        let key_other_light =
            background_plate_cache_key("Wayfarer's Rest", Some("Hearth Corner"), Some(&band_dusk));
        assert_ne!(key_a, key_other_pov);
        assert_ne!(key_a, key_other_light);

        // Same room, same POV, same lighting band (pure dialogue beat) -> skip render.
        assert!(!should_render_composition_plate(
            false, false, true, false, true
        ));
        // Location change -> render.
        assert!(should_render_composition_plate(
            true, false, true, false, true
        ));
        // POV or lighting band changed (cache key mismatch) -> render.
        assert!(should_render_composition_plate(
            false, false, true, false, false
        ));
        // Physical room disruption -> render.
        assert!(should_render_composition_plate(
            false, false, true, true, true
        ));
        // Missing anchor -> render.
        assert!(should_render_composition_plate(
            false, false, false, false, true
        ));
    }

    #[test]
    fn resolve_plate_reference_plan_skips_refs_in_composition_and_preserves_full_screen() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("ref-hero-1.png"), b"png").expect("ref 1");
        std::fs::write(dir.path().join("ref-hero-2.png"), b"png").expect("ref 2");

        let heroes = vec![
            SeatedHeroVisual {
                seat: Some(1),
                persona_id: "hero-1".to_owned(),
                display_name: "Aria".to_owned(),
                species: "Elf".to_owned(),
                class: "Ranger".to_owned(),
                description: "elf ranger in green cloak".to_owned(),
                reference_picture: Some("ref-hero-1.png".to_owned()),
                visual_condition: None,
            },
            SeatedHeroVisual {
                seat: Some(2),
                persona_id: "hero-2".to_owned(),
                display_name: "Bram".to_owned(),
                species: "Dwarf".to_owned(),
                class: "Fighter".to_owned(),
                description: "dwarf fighter in battered mail".to_owned(),
                reference_picture: Some("ref-hero-2.png".to_owned()),
                visual_condition: None,
            },
        ];

        let comp_plan = resolve_plate_reference_plan(
            SceneVisualStrategy::Composition,
            dir.path(),
            None,
            &heroes,
            &[],
            4,
        );
        assert!(comp_plan.cast_sources.is_empty());
        assert!(!comp_plan.use_cast_sheet);
        assert!(comp_plan.fallback_attached_refs.is_empty());
        assert!(comp_plan.fallback_dropped_refs.is_empty());
        assert!(!comp_plan.run_sam3_scan);
        let comp_avoid = house_avoid_terms_for_strategy(false, SceneVisualStrategy::Composition);
        assert!(comp_avoid.iter().any(|term| term == "people"));
        assert!(comp_avoid.iter().any(|term| term == "heroes"));
        assert!(
            comp_avoid
                .iter()
                .any(|term| term == "foreground silhouettes")
        );

        let full_plan = resolve_plate_reference_plan(
            SceneVisualStrategy::FullScreenReference,
            dir.path(),
            None,
            &heroes,
            &[],
            4,
        );
        assert_eq!(full_plan.cast_sources.len(), 2);
        assert!(!full_plan.use_cast_sheet);
        assert_eq!(
            full_plan.fallback_attached_refs,
            vec!["ref-hero-1.png".to_owned(), "ref-hero-2.png".to_owned()]
        );
        assert!(full_plan.fallback_dropped_refs.is_empty());
        assert!(full_plan.run_sam3_scan);
        let full_avoid =
            house_avoid_terms_for_strategy(false, SceneVisualStrategy::FullScreenReference);
        assert!(!full_avoid.iter().any(|term| term == "people"));
    }
}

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
use df_playground::fixture::PlateKind;
use df_playground::lobby::change::{RoleplayEdit, ScreenEdit};
use df_playground::lobby::model::BubbleTone;
use df_playground::overlay::{Edit, Glyph};
use df_playground::scene::{ImageSlot, SceneChange};
use df_scene_layout::{CharacterCue, CueKind, SceneLayout};

use super::turn_loop::SceneNpc;
use super::{MusicMood, clean_phrase};
use crate::imagegen::model::PictureSize;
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

static NEXT_PLATE_ORDINAL: AtomicU64 = AtomicU64::new(1);

/// Active rendered plate metadata and optional SAM3 layout cached for the current session.
#[derive(Debug, Clone)]
pub(super) struct ActivePlate {
    pub(super) location: String,
    pub(super) media: String,
    pub(super) layout: Option<SceneLayout>,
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
    scan_task: Mutex<Option<JoinHandle<()>>>,
    portrait_claimed: Mutex<HashSet<String>>,
    portrait_tasks: Mutex<Vec<JoinHandle<()>>>,
    generation: AtomicU64,
    last_plate_completed_at: Mutex<Option<Instant>>,
    active_tv_speech_until: Mutex<Option<tokio::time::Instant>>,
    active_indicator: Mutex<Option<&'static str>>,
    active_indicator_text: Mutex<Option<String>>,
    in_flight_location: Mutex<Option<String>>,
    speaker_aliases: Mutex<BTreeMap<String, Vec<String>>>,
    active: Mutex<Option<ActivePlate>>,
}

impl PlateSlot {
    pub(super) fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Bumps the generation counter and aborts any in-flight plate render (including cancelling
    /// its underlying `ImageGenerator` job via `ALPHA-162`) or SAM3 scan task without cancelling
    /// independent cached NPC portrait jobs.
    fn stop_plate_tasks(&self) {
        let next_generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        self.cancel_in_flight_job_older_than(next_generation);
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
        });
        drop(guard);
        *self
            .last_plate_completed_at
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
    }

    /// Records the latest completed plate if `generation` is still current.
    pub(super) fn record_ready(&self, generation: u64, location: String, media: String) -> bool {
        if self.generation.load(Ordering::SeqCst) != generation {
            return false;
        }
        let mut guard = self.active.lock().unwrap_or_else(PoisonError::into_inner);
        *guard = Some(ActivePlate {
            location,
            media,
            layout: None,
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

/// Builds an opening scene-plate prompt using DungeonFlux's house photography style
/// (`BriefStyle::default()`), omitting hero proper names so no names appear on signboards.
pub(super) fn build_opening_plate_prompt(
    location: &str,
    atmosphere: &str,
    heroes: &[SeatedHeroVisual],
) -> String {
    let style = BriefStyle::default();
    let place = location.trim();
    let mood = atmosphere.trim();
    let body = format!(
        "Camera & framing: {}. {} {place}. {mood}",
        CameraShot::EstablishingWide.lens_spec(),
        style.direction
    );
    append_tail_preserving_heroes_and_closing(&body, heroes, &style)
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
pub(super) fn build_turn_plate_prompt_with_conditions(
    location: &str,
    visual_prompt: &str,
    heroes: &[SeatedHeroVisual],
    scene_npcs: &[SceneNpc],
    npc_conditions: &BTreeMap<String, String>,
    editing_base: bool,
    camera_shot: CameraShot,
) -> String {
    let style = BriefStyle::default();
    let place = location.trim();
    let detail = visual_prompt.trim();
    let mut body = if editing_base {
        format!(
            "Re-frame this exact same room, lighting, architecture, and people from a fresh \
             camera angle using: {}. Edit this picture of {place} to show the next beat while \
             keeping the same room, architecture, lighting, and people consistent: {detail}. \
             {} {place}.",
            camera_shot.lens_spec(),
            style.direction
        )
    } else {
        format!(
            "Camera & framing: {}. {} {place}. {detail}",
            camera_shot.lens_spec(),
            style.direction
        )
    };
    let conditioned_npcs: Vec<String> = scene_npcs
        .iter()
        .filter_map(|npc| {
            let condition = npc_condition_for(&npc.name, npc_conditions)?;
            let look = npc_look_with_profile(
                &npc.look,
                Some(npc.voice_gender.key()),
                Some(npc.voice_age.key()),
            );
            Some(format!(
                "{look} — CURRENT PHYSICAL CONDITION visibly rendered on top of their locked \
                 reference face and clothing: {condition}"
            ))
        })
        .collect();
    if !conditioned_npcs.is_empty() {
        body.push_str(" Visible NPC physical conditions: ");
        body.push_str(&conditioned_npcs.join("; "));
        body.push('.');
    }
    append_tail_preserving_heroes_and_closing(&body, heroes, &style)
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
pub(super) fn build_room_plate_prompt_with_conditions(input: RoomPlatePromptInput<'_>) -> String {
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
    let mut body = if editing_base {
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

    let beat = truncate_chars(visual_beat.trim(), MAXIMUM_VISUAL_BEAT_CHARS);
    if !beat.is_empty() {
        body.push_str(" Current action: ");
        body.push_str(&beat);
        if !beat.ends_with('.') {
            body.push('.');
        }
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
    for occ in &room_state.occupants {
        let anchor = zone_label(&occ.zone_id);
        if !anchor.is_empty() && !occupant_anchors.contains(&anchor) {
            occupant_anchors.push(anchor);
        }
    }

    match &room_state.party_staging {
        PartyStaging::Threshold { entrance } => {
            body.push_str(" Party staging: standing on foot together at the entrance threshold (");
            body.push_str(entrance.trim());
            if occupant_anchors.is_empty() {
                body.push_str(
                    "), never seated at a table, facing inward with gaze focused on the room's \
                     central focal point and current action before moving inward.",
                );
            } else {
                body.push_str(
                    "), never seated at a table, facing inward with gaze locked on the active \
                     occupants at ",
                );
                body.push_str(&occupant_anchors.join(", "));
                body.push_str(" and the current action before moving inward.");
            }
        }
        PartyStaging::InZone { zone_id, posture } => {
            let trimmed_posture = posture.trim();
            if trimmed_posture.is_empty() {
                body.push_str(" Party staging: standing on foot at ");
                body.push_str(&zone_label(zone_id));
                body.push_str(", never seated at a table");
            } else {
                body.push_str(" Party staging: at ");
                body.push_str(&zone_label(zone_id));
                body.push_str(" (");
                body.push_str(trimmed_posture);
                body.push(')');
            }
            if occupant_anchors.is_empty() {
                body.push_str(", facing the active focal point of the current action.");
            } else {
                body.push_str(", oriented toward the active occupants at ");
                body.push_str(&occupant_anchors.join(", "));
                body.push_str(" and the current action.");
            }
        }
        PartyStaging::ForcedEvent { description } => {
            body.push_str(" Party staging: ");
            body.push_str(description.trim().trim_end_matches('.'));
            body.push_str(", all eyes snapped toward the sudden threat or focal action.");
        }
    }

    if !room_state.occupants.is_empty() {
        let figures: Vec<String> = room_state
            .occupants
            .iter()
            .map(|occ| {
                let look = npc_look_with_profile(
                    &occ.look,
                    occ.voice_gender.as_deref(),
                    occ.voice_age.as_deref(),
                );
                let anchor = zone_label(&occ.zone_id);
                let activity = occ.activity.trim();
                let mut figure = if activity.is_empty() {
                    format!("{look} at {anchor}")
                } else {
                    format!("{look} at {anchor} ({activity})")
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
        body.push_str(" Room occupants: ");
        body.push_str(&figures.join("; "));
        body.push_str(
            ". Visible heroes and occupants hold coherent mutual eye-lines focused on the \
             active exchange or focal action.",
        );
    }

    if !blueprint.architecture.trim().is_empty() {
        body.push_str(" Architecture: ");
        body.push_str(blueprint.architecture.trim());
        body.push('.');
    }
    if !blueprint.lighting.trim().is_empty() {
        body.push_str(" Lighting: ");
        body.push_str(blueprint.lighting.trim());
        body.push('.');
    }
    if !blueprint.palette.trim().is_empty() {
        body.push_str(" Materials and tones: ");
        body.push_str(blueprint.palette.trim());
        body.push('.');
    }
    if !blueprint.entry_threshold.trim().is_empty() {
        body.push_str(" Entry threshold: ");
        body.push_str(blueprint.entry_threshold.trim());
        body.push('.');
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
        body.push_str(" Layout zones: ");
        body.push_str(&zones.join("; "));
        body.push('.');
    }

    if !room_state.state_changes.is_empty() {
        body.push_str(" Persistent room changes: ");
        body.push_str(&room_state.state_changes.join("; "));
        body.push('.');
    }

    append_tail_preserving_heroes_and_closing(&body, heroes, &style)
}

fn append_tail_preserving_heroes_and_closing(
    body: &str,
    heroes: &[SeatedHeroVisual],
    style: &BriefStyle,
) -> String {
    let mut tail = String::new();
    append_party_visuals(&mut tail, heroes);
    append_eye_line_direction(&mut tail);
    append_posture_direction(&mut tail);
    append_house_closing(&mut tail, style);
    let budget = MAXIMUM_SCENE_PROMPT_CHARS.saturating_sub(tail.chars().count());
    let mut prompt = truncate_chars(body, budget);
    prompt.push_str(&tail);
    prompt
}

fn append_eye_line_direction(prompt: &mut String) {
    prompt.push(' ');
    prompt.push_str(HOUSE_EYE_LINE_DIRECTION);
}

fn append_posture_direction(prompt: &mut String) {
    prompt.push(' ');
    prompt.push_str(HOUSE_POSTURE_DIRECTION);
}

fn append_party_visuals(prompt: &mut String, heroes: &[SeatedHeroVisual]) {
    if heroes.is_empty() {
        return;
    }
    let figures: Vec<String> = heroes
        .iter()
        .take(6)
        .map(|hero| {
            let summary = truncate_chars(hero.description.trim(), MAXIMUM_HERO_INLINE_CHARS);
            match hero
                .visual_condition
                .as_deref()
                .map(str::trim)
                .filter(|cond| !cond.is_empty())
                .map(|cond| truncate_chars(cond, MAXIMUM_VISUAL_CONDITION_CHARS))
            {
                Some(condition) => format!(
                    "a person ({summary}; CURRENT PHYSICAL CONDITION — visibly render on top of \
                     their locked reference face and clothing: {condition})"
                ),
                None => format!("a person ({summary})"),
            }
        })
        .collect();
    prompt.push_str(" People in the scene: ");
    prompt.push_str(&figures.join("; "));
    prompt.push('.');
}

fn append_house_closing(prompt: &mut String, style: &BriefStyle) {
    prompt.push(' ');
    prompt.push_str(&style.writing);
    prompt.push(' ');
    prompt.push_str(HOUSE_PHOTOREALISM_CLOSING);
}

fn house_avoid_terms() -> Vec<String> {
    let mut avoid = BriefStyle::default().avoid;
    for extra in ["watermarks", "explicit content"] {
        if !avoid.iter().any(|item| item == extra) {
            avoid.push(extra.to_owned());
        }
    }
    avoid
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
/// `"Moving to <Location>"` for room transitions (`ALPHA-155`).
pub(super) fn spawn_scene_plate_render_with_title(
    app: Arc<AppState>,
    plate_slot: Arc<PlateSlot>,
    spec: PlateRenderSpec,
    custom_title: Option<String>,
) {
    let generator = app.image_generator();
    if !generator.generates() {
        app.record_line(format!(
            "NARRATIVE scene_plate_skipped kind={} reason=disabled",
            spec.kind
        ));
        return;
    }

    let media_dir = media_directory(app.playground().files());
    let limits = generator.backend_limits();
    let base = spec
        .continuity_base
        .filter(|candidate| is_existing_media_picture(&media_dir, candidate));
    let ref_room = limits
        .maximum_pictures
        .saturating_sub(usize::from(base.is_some()));

    let mut attached_refs = Vec::new();
    let mut dropped_refs = Vec::new();
    for hero in &spec.heroes {
        let Some(picture) = hero.reference_picture.as_ref() else {
            continue;
        };
        if attached_refs.contains(picture) {
            continue;
        }
        if attached_refs.len() < ref_room {
            attached_refs.push(picture.clone());
        } else {
            dropped_refs.push(picture.clone());
        }
    }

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

    app.record_line(format!(
        "NARRATIVE scene_plate_request kind={kind} media={media_name} base={} count={} \
         left_out={} generation={my_generation}",
        base.as_deref().unwrap_or("-"),
        attached_refs.len(),
        dropped_refs.len()
    ));

    let task_app = Arc::clone(&app);
    let task_slot = Arc::clone(&plate_slot);
    let handle = tokio::spawn(async move {
        set_plate_indicator_if_idle_or_replacing(&task_app, &banner_title, prior_banner.as_deref())
            .await;
        let avoid = house_avoid_terms();
        let built = ImageRequest::new(
            &prompt,
            &media_name,
            Some(Purpose::Plate),
            Some(native_plate_aspect()),
        )
        .and_then(|request| match &base {
            Some(base_file) => request.editing(base_file),
            None => Ok(request),
        })
        .and_then(|request| request.following(&attached_refs))
        .map(|request| request.avoiding(&avoid).leaving_out(&dropped_refs));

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
                        if !task_slot.record_ready(
                            my_generation,
                            location.clone(),
                            provenance.media_file.clone(),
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
                                "NARRATIVE scene_plate_ready kind={kind} media={} count={}",
                                provenance.media_file,
                                attached_refs.len()
                            ));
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
            let avoid = house_avoid_terms();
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
    if let Some(story) = app.narrative().load_story(app) {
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

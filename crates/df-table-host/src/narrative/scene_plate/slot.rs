//! Session-owned lifecycle, cancellation, and active-plate metadata cell ([`PlateSlot`]).

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use tokio::task::JoinHandle;

use df_scene_layout::SceneLayout;

use super::sam_regions::{match_speaker_in_layout, other_layout_labels};
use crate::imagegen::ImageGenerator;
use crate::narrative::clean_phrase;
use crate::speech::Speech;

/// Maximum renamed NPC alias entries tracked per session plate slot (`ALPHA-144`, `ALPHA-145`).
const MAXIMUM_SPEAKER_ALIASES: usize = 64;
/// Maximum historical aliases retained per renamed NPC slug (`ALPHA-144`).
const MAXIMUM_ALIASES_PER_SPEAKER: usize = 8;

fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Active rendered plate metadata and optional SAM3 layout cached for the current session.
#[derive(Debug, Clone)]
struct ActivePlate {
    location: String,
    media: String,
    layout: Option<SceneLayout>,
    background_cache_key: Option<String>,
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

/// Generation-guarded task + `ImageGenerator` job cancellation slot shared by room-plate and
/// beat-inset pipelines (`ALPHA-162`).
#[derive(Debug, Default)]
struct GenerationTaskSlot {
    task: Mutex<Option<JoinHandle<()>>>,
    in_flight_job: Mutex<Option<InFlightPlateJob>>,
    generation: AtomicU64,
}

impl GenerationTaskSlot {
    fn current_generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }

    fn next_generation(&self) -> u64 {
        self.generation.fetch_add(1, Ordering::SeqCst) + 1
    }

    fn is_in_flight(&self) -> bool {
        lock_unpoisoned(&self.task)
            .as_ref()
            .is_some_and(|handle| !handle.is_finished())
    }

    fn record_job(&self, generation: u64, job_id: u64, generator: Weak<ImageGenerator>) -> bool {
        let mut guard = lock_unpoisoned(&self.in_flight_job);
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

    fn clear_job(&self, generation: u64) {
        let mut guard = lock_unpoisoned(&self.in_flight_job);
        if guard
            .as_ref()
            .is_some_and(|job| job.generation == generation)
        {
            *guard = None;
        }
    }

    fn cancel_job_older_than(&self, min_generation: u64) {
        let earlier = {
            let mut guard = lock_unpoisoned(&self.in_flight_job);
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

    fn replace_task(&self, generation: u64, handle: JoinHandle<()>) -> bool {
        self.cancel_job_older_than(generation);
        let earlier = lock_unpoisoned(&self.task).replace(handle);
        if let Some(earlier) = earlier {
            let was_running = !earlier.is_finished();
            earlier.abort();
            return was_running;
        }
        false
    }

    fn stop(&self) {
        let next_generation = self.next_generation();
        self.cancel_job_older_than(next_generation);
        if let Some(handle) = lock_unpoisoned(&self.task).take() {
            handle.abort();
        }
    }
}

/// Shared lifecycle cell for one session's in-flight scene-plate render, background SAM3 scan,
/// monotonic generation counter, completion timestamp, active TV banner label, latest completed
/// plate metadata, renamed NPC SAM3 aliases (`ALPHA-144`, `ALPHA-145`), active TV speech deadline
/// (`ALPHA-166`), and deduplicated background NPC portrait jobs (`ALPHA-113`).
#[derive(Debug, Default)]
pub(in crate::narrative) struct PlateSlot {
    render: GenerationTaskSlot,
    beat: GenerationTaskSlot,
    scan_task: Mutex<Option<JoinHandle<()>>>,
    portrait_claimed: Mutex<HashSet<String>>,
    portrait_tasks: Mutex<Vec<JoinHandle<()>>>,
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
    pub(in crate::narrative) fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Bumps the generation counter and aborts any in-flight plate render (including cancelling
    /// its underlying `ImageGenerator` job via `ALPHA-162`), beat inset task, or SAM3 scan task
    /// without cancelling independent cached NPC portrait jobs.
    pub(super) fn stop_plate_tasks(&self) {
        let next_generation = self.render.next_generation();
        self.render.cancel_job_older_than(next_generation);
        self.stop_beat_tasks();
        if let Some(handle) = lock_unpoisoned(&self.render.task).take() {
            handle.abort();
        }
        if let Some(handle) = lock_unpoisoned(&self.scan_task).take() {
            handle.abort();
        }
        *lock_unpoisoned(&self.active_indicator) = None;
        *lock_unpoisoned(&self.active_indicator_text) = None;
        *lock_unpoisoned(&self.in_flight_location) = None;
        *lock_unpoisoned(&self.in_flight_background_key) = None;
        *lock_unpoisoned(&self.last_plate_completed_at) = None;
    }

    /// Bumps the generation counter and aborts all session-owned plate, SAM3 scan, and NPC
    /// portrait tasks.
    pub(in crate::narrative) fn stop(&self) {
        self.stop_plate_tasks();
        let tasks = std::mem::take(&mut *lock_unpoisoned(&self.portrait_tasks));
        for handle in tasks {
            handle.abort();
        }
        lock_unpoisoned(&self.portrait_claimed).clear();
        lock_unpoisoned(&self.speaker_aliases).clear();
        *lock_unpoisoned(&self.active_tv_speech_until) = None;
    }

    /// Records the live deadline until which an actively voiced/displayed speaker bubble on the TV
    /// must be preserved across background scene-plate swaps (`ALPHA-166`).
    pub(in crate::narrative) fn set_active_speech_until(
        &self,
        until: Option<tokio::time::Instant>,
    ) {
        *lock_unpoisoned(&self.active_tv_speech_until) = until;
    }

    /// Returns `true` when a live TV speech window is still active (`ALPHA-166`).
    pub(in crate::narrative) fn has_active_speech(&self) -> bool {
        lock_unpoisoned(&self.active_tv_speech_until)
            .is_some_and(|until| until > tokio::time::Instant::now())
    }

    pub(super) fn next_generation(&self) -> u64 {
        self.render.next_generation()
    }

    /// Tracks the started `ImageGenerator` job for `generation` so `replace_render_task` or
    /// `stop` can cancel the backend process immediately (`ALPHA-162`). Returns `false` and
    /// immediately cancels `job_id` if `generation` was already superseded.
    pub(super) fn record_in_flight_job(
        &self,
        generation: u64,
        job_id: u64,
        generator: Weak<ImageGenerator>,
    ) -> bool {
        self.render.record_job(generation, job_id, generator)
    }

    /// Clears the tracked `ImageGenerator` job if it still belongs to `generation`.
    pub(super) fn clear_in_flight_job(&self, generation: u64) {
        self.render.clear_job(generation);
    }

    /// Bumps the beat-inset generation and aborts any in-flight beat inset task without touching
    /// the room anchor render task.
    pub(in crate::narrative) fn stop_beat_tasks(&self) {
        self.beat.stop();
    }

    pub(super) fn next_beat_generation(&self) -> u64 {
        self.beat.next_generation()
    }

    pub(super) fn current_beat_generation(&self) -> u64 {
        self.beat.current_generation()
    }

    pub(super) fn record_beat_in_flight_job(
        &self,
        generation: u64,
        job_id: u64,
        generator: Weak<ImageGenerator>,
    ) -> bool {
        self.beat.record_job(generation, job_id, generator)
    }

    pub(super) fn clear_beat_in_flight_job(&self, generation: u64) {
        self.beat.clear_job(generation);
    }

    pub(super) fn replace_beat_task(&self, generation: u64, handle: JoinHandle<()>) -> bool {
        self.beat.replace_task(generation, handle)
    }

    /// Claims one-shot portrait generation ownership for `slug` in this session (`ALPHA-113`).
    /// Returns `true` only the first time `slug` is claimed so an NPC is never generated twice.
    pub(in crate::narrative) fn claim_npc_portrait(&self, slug: &str) -> bool {
        lock_unpoisoned(&self.portrait_claimed).insert(slug.to_ascii_lowercase())
    }

    /// Carries portrait generation claim ownership across an NPC rename (`ALPHA-144`) so an
    /// already-claimed placeholder NPC never spawns a second duplicate portrait job under their
    /// newly revealed name.
    pub(in crate::narrative) fn migrate_npc_portrait_claim(&self, old_name: &str, new_name: &str) {
        let (Some(old_slug), Some(new_slug)) = (
            Speech::npc_voice_slug(old_name),
            Speech::npc_voice_slug(new_name),
        ) else {
            return;
        };
        let mut claimed = lock_unpoisoned(&self.portrait_claimed);
        if claimed.contains(&old_slug) {
            claimed.insert(new_slug);
        }
    }

    /// Registers `old_name` (and its canonical slug plus any earlier aliases) as a SAM3 layout
    /// lookup alias for `new_name` so `find_speaker_region(new_name)` immediately anchors onto
    /// the existing plate's region without waiting for a fresh plate scan (`ALPHA-144`,
    /// `ALPHA-145`).
    pub(in crate::narrative) fn register_speaker_alias(&self, old_name: &str, new_name: &str) {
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
        let mut guard = lock_unpoisoned(&self.speaker_aliases);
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

    pub(super) fn track_portrait_task(&self, handle: JoinHandle<()>) {
        let mut guard = lock_unpoisoned(&self.portrait_tasks);
        guard.retain(|existing| !existing.is_finished());
        guard.push(handle);
    }

    /// Current generation number.
    pub(in crate::narrative) fn current_generation(&self) -> u64 {
        self.render.current_generation()
    }

    /// Whether a scene-plate render task is currently running in this slot (`ALPHA-059`).
    pub(in crate::narrative) fn is_render_in_flight(&self) -> bool {
        self.render.is_in_flight()
    }

    /// Whether a scene-plate render is currently in flight for `location` (`ALPHA-137`).
    pub(in crate::narrative) fn is_rendering_location(&self, location: &str) -> bool {
        if !self.is_render_in_flight() {
            return false;
        }
        let wanted = clean_phrase(location);
        lock_unpoisoned(&self.in_flight_location)
            .as_deref()
            .is_some_and(|in_flight| clean_phrase(in_flight).eq_ignore_ascii_case(&wanted))
    }

    pub(super) fn set_in_flight_location(&self, location: String) {
        *lock_unpoisoned(&self.in_flight_location) = Some(location);
    }

    pub(super) fn set_in_flight_background_key(&self, key: Option<String>) {
        *lock_unpoisoned(&self.in_flight_background_key) = key;
    }

    /// Returns the deterministic composition background cache key currently displayed on the TV,
    /// if the active plate was rendered in [`super::policy::SceneVisualStrategy::Composition`] mode.
    pub(in crate::narrative) fn active_background_key(&self) -> Option<String> {
        lock_unpoisoned(&self.active)
            .as_ref()
            .and_then(|plate| plate.background_cache_key.clone())
    }

    /// Returns `true` when `cache_key` matches either the currently displayed composition
    /// background plate or an in-flight composition background render.
    pub(in crate::narrative) fn has_background_key_active_or_in_flight(
        &self,
        cache_key: &str,
    ) -> bool {
        if self
            .active_background_key()
            .as_deref()
            .is_some_and(|active| active == cache_key)
        {
            return true;
        }
        self.is_render_in_flight()
            && lock_unpoisoned(&self.in_flight_background_key)
                .as_deref()
                .is_some_and(|in_flight| in_flight == cache_key)
    }

    /// Returns the active TV banner label (`"Painting the scene..."` or `"Updating the scene..."`)
    /// while a plate render is in flight (`ALPHA-066`).
    pub(in crate::narrative) fn active_indicator(&self) -> Option<&'static str> {
        if !self.is_render_in_flight() {
            return None;
        }
        *lock_unpoisoned(&self.active_indicator)
    }

    /// Returns the exact active TV banner text (e.g. `"Moving to Wayfarer's Rest"` or
    /// `"Updating the scene..."`) while a plate render is in flight (`ALPHA-155`).
    pub(in crate::narrative) fn active_indicator_text(&self) -> Option<String> {
        if !self.is_render_in_flight() {
            return None;
        }
        lock_unpoisoned(&self.active_indicator_text).clone()
    }

    pub(super) fn set_indicator(&self, indicator: &'static str, display_text: String) {
        *lock_unpoisoned(&self.active_indicator) = Some(indicator);
        *lock_unpoisoned(&self.active_indicator_text) = Some(display_text);
    }

    pub(super) fn clear_indicator_if_generation(&self, generation: u64) {
        if self.render.current_generation() == generation {
            *lock_unpoisoned(&self.active_indicator) = None;
            *lock_unpoisoned(&self.active_indicator_text) = None;
            *lock_unpoisoned(&self.in_flight_location) = None;
            *lock_unpoisoned(&self.in_flight_background_key) = None;
        }
    }

    /// Elapsed duration since the most recent completed scene plate, if any (`ALPHA-059`).
    pub(in crate::narrative) fn elapsed_since_last_plate(&self) -> Option<Duration> {
        lock_unpoisoned(&self.last_plate_completed_at).map(|completed| completed.elapsed())
    }

    /// Returns the active plate media file if it belongs to `location` (for edit continuity).
    pub(in crate::narrative) fn continuity_base_for(&self, location: &str) -> Option<String> {
        let wanted = clean_phrase(location);
        let guard = lock_unpoisoned(&self.active);
        guard.as_ref().and_then(|plate| {
            clean_phrase(&plate.location)
                .eq_ignore_ascii_case(&wanted)
                .then(|| plate.media.clone())
        })
    }

    /// Returns the currently active plate media file, if any.
    pub(in crate::narrative) fn active_media(&self) -> Option<String> {
        let guard = lock_unpoisoned(&self.active);
        guard.as_ref().map(|plate| plate.media.clone())
    }

    /// Returns the location name rendered on the currently active TV plate, if any (`ALPHA-107`).
    pub(in crate::narrative) fn active_location(&self) -> Option<String> {
        let guard = lock_unpoisoned(&self.active);
        guard.as_ref().map(|plate| plate.location.clone())
    }

    /// Seeds the slot with a restored plate and optional SAM3 layout after a session restart
    /// (`ALPHA-058`).
    pub(in crate::narrative) fn seed_restored(
        &self,
        location: String,
        media: String,
        layout: Option<SceneLayout>,
    ) {
        let mut guard = lock_unpoisoned(&self.active);
        *guard = Some(ActivePlate {
            location,
            media,
            layout,
            background_cache_key: None,
        });
        drop(guard);
        *lock_unpoisoned(&self.last_plate_completed_at) = Some(Instant::now());
    }

    /// Records the latest completed plate if `generation` is still current.
    #[cfg(test)]
    pub(in crate::narrative) fn record_ready(
        &self,
        generation: u64,
        location: String,
        media: String,
    ) -> bool {
        self.record_ready_with_key(generation, location, media, None)
    }

    /// Records the latest completed plate and optional composition background cache key if
    /// `generation` is still current.
    pub(in crate::narrative) fn record_ready_with_key(
        &self,
        generation: u64,
        location: String,
        media: String,
        background_cache_key: Option<String>,
    ) -> bool {
        if self.render.current_generation() != generation {
            return false;
        }
        let mut guard = lock_unpoisoned(&self.active);
        *guard = Some(ActivePlate {
            location,
            media,
            layout: None,
            background_cache_key,
        });
        drop(guard);
        *lock_unpoisoned(&self.last_plate_completed_at) = Some(Instant::now());
        true
    }

    /// Attaches a scanned SAM3 `SceneLayout` to the active plate if `generation` is still current.
    pub(in crate::narrative) fn set_layout(&self, generation: u64, layout: SceneLayout) -> bool {
        if self.render.current_generation() != generation {
            return false;
        }
        let mut guard = lock_unpoisoned(&self.active);
        if let Some(plate) = guard.as_mut() {
            plate.layout = Some(layout);
            return true;
        }
        false
    }

    /// Replaces the tracked render handle, aborting any earlier in-flight task and cancelling its
    /// underlying `ImageGenerator` job (`ALPHA-162`). Returns `true` when an unfinished prior task
    /// was aborted.
    pub(super) fn replace_render_task(&self, generation: u64, handle: JoinHandle<()>) -> bool {
        self.render.replace_task(generation, handle)
    }

    /// Replaces the tracked SAM3 scan handle, aborting any earlier in-flight scan.
    pub(super) fn replace_scan_task(&self, handle: JoinHandle<()>) {
        let earlier = lock_unpoisoned(&self.scan_task).replace(handle);
        if let Some(earlier) = earlier {
            earlier.abort();
        }
    }

    /// Looks up a matching character region in the active plate's cached SAM3 layout by normalized
    /// id slug, exact display name, unambiguous first-name match (`ALPHA-057`), or any registered
    /// rename alias (`ALPHA-144`, `ALPHA-145`). Returns `(matched_label, other_labels, media)`.
    pub(in crate::narrative) fn find_speaker_region(
        &self,
        speaker_name: &str,
    ) -> Option<(String, Vec<String>, String)> {
        let aliases: Vec<String> = Speech::npc_voice_slug(speaker_name)
            .and_then(|slug| lock_unpoisoned(&self.speaker_aliases).get(&slug).cloned())
            .unwrap_or_default();
        let guard = lock_unpoisoned(&self.active);
        let plate = guard.as_ref()?;
        let layout = plate.layout.as_ref()?;
        let matched = match_speaker_in_layout(layout, speaker_name).or_else(|| {
            aliases
                .iter()
                .find_map(|alias| match_speaker_in_layout(layout, alias))
        })?;
        let others = other_layout_labels(layout, &matched);
        Some((matched, others, plate.media.clone()))
    }
}

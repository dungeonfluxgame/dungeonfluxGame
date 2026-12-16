//! Speculative 1-hop multi-POV background plate pre-warming and cached POV registry (Phase 2B).
//!
//! Pre-renders empty-environment [`SceneVisualStrategy::Composition`] background plates for the
//! party's current location and its 1-hop adjacent exits using [`StorySpineState::prewarm_plan`]:
//! - `LocationLightingMode::IndoorFixed` locations share a single `"indoor_fixed"` lighting band
//!   so indoor dungeon/interior POVs are rendered once and reused across the entire campaign arc.
//! - `LocationLightingMode::OutdoorWindowed` locations key by `DayPeriod::from_hour(clock.hour)`
//!   (and can look ahead to the next `DayPeriod` when within `PREWARM_LOOKAHEAD_MINUTES`).
//! - Within each location, POV 1 renders first as the architectural anchor; POV `2..N` pass POV
//!   1's rendered plate as a visual reference (`ImageRequest::following`) for consistent
//!   architecture across every camera angle.
//! - Speculative jobs for locations outside `{current_location_id} ∪ plan.adjacent_locations` are
//!   cancelled immediately (both Tokio task and underlying `ImageGenerator` job) to avoid spending
//!   credits when the party veers off-route.

#![allow(
    dead_code,
    reason = "Phase 2B prewarm scheduler and registry; wired into turn_loop in Phase 2C"
)]

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, Weak};

use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;
use tokio::task::JoinHandle;

use df_imagery::prompt_budget::truncate_at_word_boundary;

use super::scene_plate::{
    BackgroundPlatePromptInput, CameraShot, SCENE_PLATE_TIMEOUT, SceneVisualStrategy,
    build_composition_background_prompt, native_plate_aspect, parse_bool_env,
    scene_visual_strategy_from_env,
};
use super::story_spine::{
    DayPeriod, LocationLightingMode, LocationPlan, LocationPov, PREWARM_LOOKAHEAD_MINUTES,
    PrewarmPlan, StorySpineState, WorldClock, WorldTimestamp,
};
use crate::imagegen::limits::MAXIMUM_NAME_CHARS;
use crate::imagegen::model::{SheetPick, maximum_prompt_chars};
use crate::imagegen::{ImageGenerator, ImageRequest, JobState, JobView, Purpose};
use crate::media_library::media_directory;
use crate::movement::brief::BriefStyle;
use crate::state::AppState;

/// Environment variable toggling speculative 1-hop location POV pre-warming (default `true` when
/// [`SceneVisualStrategy::Composition`] is active; always disabled for
/// [`SceneVisualStrategy::FullScreenReference`]).
pub(crate) const LOCATION_PREWARM_VARIABLE: &str = "DF_LOCATION_PREWARM";
/// Subdirectory inside `<players_dir>/` holding `pov-cache.json` and pre-rendered POV PNGs.
pub(crate) const PREWARM_DIRECTORY_NAME: &str = "prewarm";
/// Atomic JSON registry file inside `<players_dir>/prewarm/`.
pub(crate) const PREWARM_CACHE_FILE: &str = "pov-cache.json";
/// Current schema version persisted in `pov-cache.json`.
pub(crate) const PREWARM_CACHE_SCHEMA_VERSION: u8 = 1;
/// Lighting-band key shared by all [`LocationLightingMode::IndoorFixed`] locations regardless of
/// `WorldClock`.
pub(crate) const INDOOR_FIXED_LIGHTING_BAND: &str = "indoor_fixed";
/// Maximum concurrent speculative POV background-plate generation jobs.
pub(crate) const MAXIMUM_CONCURRENT_PREWARM_JOBS: usize = 2;

/// Architectural continuity cue appended to POV `2..N` prompts when anchored to POV 1's rendered
/// plate.
const POV_ANCHOR_CONTINUITY_DIRECTION: &str = concat!(
    "Architectural continuity: match the exact room layout, stone/timber materials, architectural ",
    "proportions, lighting palette, and atmosphere from the attached establishing reference plate ",
    "while shifting the camera to this new angle."
);

/// Negative-prompt terms ensuring pre-warmed composition plates remain strictly character-free.
const PREWARM_EMPTY_ENVIRONMENT_AVOID_TERMS: &[&str] = &[
    "watermarks",
    "explicit content",
    "people",
    "person",
    "characters",
    "heroes",
    "npcs",
    "figures",
    "silhouettes",
    "crowd",
    "portraits",
    "faces",
    "hands",
];

/// Pure resolver determining whether speculative location POV pre-warming is enabled for `strategy`
/// and optional `DF_LOCATION_PREWARM` environment text.
#[must_use]
pub(crate) fn location_prewarm_enabled_for(
    strategy: SceneVisualStrategy,
    raw_env: Option<&str>,
) -> bool {
    if !strategy.is_composition() {
        return false;
    }
    parse_bool_env(raw_env, true)
}

/// Resolves whether speculative location POV pre-warming is currently enabled from the environment.
#[must_use]
pub(crate) fn location_prewarm_enabled() -> bool {
    location_prewarm_enabled_for(
        scene_visual_strategy_from_env(),
        crate::environment::text(LOCATION_PREWARM_VARIABLE).as_deref(),
    )
}

/// Returns the deterministic lighting band for `lighting_mode` at `clock`:
/// - `LocationLightingMode::IndoorFixed` -> always `"indoor_fixed"`
/// - `LocationLightingMode::OutdoorWindowed` -> `DayPeriod::from_hour(clock.hour).key()`
#[must_use]
pub(crate) const fn lighting_band_for_location(
    lighting_mode: LocationLightingMode,
    clock: WorldTimestamp,
) -> &'static str {
    match lighting_mode {
        LocationLightingMode::IndoorFixed => INDOOR_FIXED_LIGHTING_BAND,
        LocationLightingMode::OutdoorWindowed => DayPeriod::from_hour(clock.hour).key(),
    }
}

/// Returns the next cyclic [`DayPeriod`] after `period`.
#[must_use]
pub(crate) const fn next_day_period(period: DayPeriod) -> DayPeriod {
    match period {
        DayPeriod::Dawn => DayPeriod::Morning,
        DayPeriod::Morning => DayPeriod::Midday,
        DayPeriod::Midday => DayPeriod::Afternoon,
        DayPeriod::Afternoon => DayPeriod::Dusk,
        DayPeriod::Dusk => DayPeriod::Evening,
        DayPeriod::Evening => DayPeriod::Night,
        DayPeriod::Night => DayPeriod::Midnight,
        DayPeriod::Midnight => DayPeriod::Dawn,
    }
}

/// Representative hour (`0..=23`) corresponding to `period` for constructing lookahead
/// [`WorldClock`] prompts.
#[must_use]
const fn representative_hour_for_period(period: DayPeriod) -> u8 {
    match period {
        DayPeriod::Dawn => 6,
        DayPeriod::Morning => 9,
        DayPeriod::Midday => 12,
        DayPeriod::Afternoon => 15,
        DayPeriod::Dusk => 18,
        DayPeriod::Evening => 20,
        DayPeriod::Night => 23,
        DayPeriod::Midnight => 0,
    }
}

/// Parses a `DayPeriod` from its canonical snake_case key.
#[must_use]
fn day_period_from_key(key: &str) -> Option<DayPeriod> {
    match key {
        "dawn" => Some(DayPeriod::Dawn),
        "morning" => Some(DayPeriod::Morning),
        "midday" => Some(DayPeriod::Midday),
        "afternoon" => Some(DayPeriod::Afternoon),
        "dusk" => Some(DayPeriod::Dusk),
        "evening" => Some(DayPeriod::Evening),
        "night" => Some(DayPeriod::Night),
        "midnight" => Some(DayPeriod::Midnight),
        _ => None,
    }
}

/// Returns the active lighting band plus an optional upcoming [`DayPeriod`] band when an
/// [`LocationLightingMode::OutdoorWindowed`] location is within `PREWARM_LOOKAHEAD_MINUTES` of a
/// period transition.
#[must_use]
pub(crate) fn lookahead_lighting_bands(
    lighting_mode: LocationLightingMode,
    clock: WorldTimestamp,
) -> Vec<String> {
    match lighting_mode {
        LocationLightingMode::IndoorFixed => vec![INDOOR_FIXED_LIGHTING_BAND.to_owned()],
        LocationLightingMode::OutdoorWindowed => {
            let current = DayPeriod::from_hour(clock.hour);
            let mut bands = vec![current.key().to_owned()];
            let upcoming = DayPeriod::from_hour(clock.plus_minutes(PREWARM_LOOKAHEAD_MINUTES).hour);
            if upcoming != current {
                bands.push(upcoming.key().to_owned());
            }
            bands
        }
    }
}

/// Normalizes a key segment (location id, pov id, or lighting band) to trimmed lowercase ASCII.
#[must_use]
fn normalize_key_segment(raw: &str) -> String {
    raw.trim().to_ascii_lowercase()
}

/// Sanitizes an arbitrary identifier into a filename-safe slug containing only lowercase ASCII
/// letters, digits, `-`, and `_`.
#[must_use]
pub(crate) fn sanitize_prewarm_slug(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_sep = false;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_sep = false;
        } else if ch == '_' {
            if !prev_sep && !out.is_empty() {
                out.push('_');
                prev_sep = true;
            }
        } else if !prev_sep && !out.is_empty() {
            out.push('-');
            prev_sep = true;
        }
    }
    let trimmed = out.trim_matches(|ch| ch == '-' || ch == '_');
    if trimmed.is_empty() {
        "unknown".to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// Composite cache key identifying one pre-rendered background POV plate.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub(crate) struct PrewarmPlateKey {
    pub(crate) location_id: String,
    pub(crate) pov_id: String,
    pub(crate) lighting_band: String,
}

impl PrewarmPlateKey {
    /// Builds a normalized [`PrewarmPlateKey`] using `lighting_mode` and `clock`.
    #[must_use]
    pub(crate) fn new(
        location_id: &str,
        pov_id: &str,
        lighting_mode: LocationLightingMode,
        clock: WorldTimestamp,
    ) -> Self {
        Self::with_band(
            location_id,
            pov_id,
            lighting_band_for_location(lighting_mode, clock),
        )
    }

    /// Builds a normalized [`PrewarmPlateKey`] with an explicit `lighting_band`.
    #[must_use]
    pub(crate) fn with_band(location_id: &str, pov_id: &str, lighting_band: &str) -> Self {
        Self {
            location_id: normalize_key_segment(location_id),
            pov_id: normalize_key_segment(pov_id),
            lighting_band: normalize_key_segment(lighting_band),
        }
    }

    /// Returns a copy with all segments normalized.
    #[must_use]
    pub(crate) fn normalized(&self) -> Self {
        Self::with_band(&self.location_id, &self.pov_id, &self.lighting_band)
    }
}

/// Returns the sanitized media stem `pov-<location>-<pov>-<band>` (bounded to
/// `MAXIMUM_NAME_CHARS` so `ImageRequest::new` always accepts it).
#[must_use]
pub(crate) fn prewarm_plate_stem(key: &PrewarmPlateKey) -> String {
    let loc = sanitize_prewarm_slug(&key.location_id);
    let pov = sanitize_prewarm_slug(&key.pov_id);
    let band = sanitize_prewarm_slug(&key.lighting_band);
    let full = format!("pov-{loc}-{pov}-{band}");
    if full.len() <= MAXIMUM_NAME_CHARS {
        return full;
    }
    // Deterministically cap each segment so the combined name always fits `MAXIMUM_NAME_CHARS`.
    let band_cap: String = band.chars().take(24).collect();
    let pov_cap: String = pov.chars().take(32).collect();
    let remaining = MAXIMUM_NAME_CHARS
        .saturating_sub("pov-".len() + 2 + band_cap.len() + pov_cap.len())
        .max(1);
    let loc_cap: String = loc.chars().take(remaining).collect();
    format!("pov-{loc_cap}-{pov_cap}-{band_cap}")
}

/// Returns the deterministic PNG filename `pov-<location>-<pov>-<band>.png` stored under
/// `<players_dir>/prewarm/`.
#[must_use]
pub(crate) fn prewarm_plate_filename(key: &PrewarmPlateKey) -> String {
    format!("{}.png", prewarm_plate_stem(key))
}

/// Returns `<players_dir>/prewarm`.
#[must_use]
pub(crate) fn prewarm_directory(players_dir: &Path) -> PathBuf {
    players_dir.join(PREWARM_DIRECTORY_NAME)
}

/// Returns `<players_dir>/prewarm/pov-cache.json`.
#[must_use]
pub(crate) fn prewarm_cache_path(players_dir: &Path) -> PathBuf {
    prewarm_directory(players_dir).join(PREWARM_CACHE_FILE)
}

/// One cached pre-rendered POV background plate entry persisted in `pov-cache.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PrewarmPlateEntry {
    pub(crate) key: PrewarmPlateKey,
    /// Media-library filename served to `/tv` and attachable as an `ImageRequest::following`
    /// visual reference (e.g. `pov-sunken_crypt-establishing-indoor_fixed.png`).
    pub(crate) media_file: String,
    /// Filename mirrored inside `<players_dir>/prewarm/` (e.g.
    /// `pov-sunken_crypt-establishing-indoor_fixed.png`).
    pub(crate) prewarm_file: String,
    /// For POV `2..N`, the POV 1 media filename used as visual reference.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) anchor_media_file: Option<String>,
}

/// Disk representation of `<players_dir>/prewarm/pov-cache.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct PersistedPrewarmCache {
    schema_version: u8,
    entries: Vec<PrewarmPlateEntry>,
}

/// Cached POV background-plate registry persisted atomically to
/// `<players_dir>/prewarm/pov-cache.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct PrewarmRegistry {
    entries: BTreeMap<PrewarmPlateKey, PrewarmPlateEntry>,
}

impl PrewarmRegistry {
    /// Creates an empty registry.
    #[must_use]
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Number of cached POV plates in the registry.
    #[must_use]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` when no POV plates are cached.
    #[must_use]
    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Returns `true` if `key` is already cached.
    #[must_use]
    pub(crate) fn contains(&self, key: &PrewarmPlateKey) -> bool {
        self.entries.contains_key(&key.normalized())
    }

    /// Returns the full cached entry for `key`, if present.
    #[must_use]
    pub(crate) fn get(&self, key: &PrewarmPlateKey) -> Option<&PrewarmPlateEntry> {
        self.entries.get(&key.normalized())
    }

    /// Inserts or updates a cached POV plate entry (normalizing its key).
    pub(crate) fn record(&mut self, mut entry: PrewarmPlateEntry) {
        entry.key = entry.key.normalized();
        self.entries.insert(entry.key.clone(), entry);
    }

    /// Pure lookup returning the cached media path for `(location_id, pov_id, lighting_mode,
    /// clock)` for instant zero-wait POV crossfades.
    #[must_use]
    pub(crate) fn lookup_cached_pov(
        &self,
        location_id: &str,
        pov_id: &str,
        lighting_mode: LocationLightingMode,
        clock: WorldTimestamp,
    ) -> Option<String> {
        let key = PrewarmPlateKey::new(location_id, pov_id, lighting_mode, clock);
        self.lookup_by_key(&key)
    }

    /// Pure lookup returning the cached media path for an explicit [`PrewarmPlateKey`].
    #[must_use]
    pub(crate) fn lookup_by_key(&self, key: &PrewarmPlateKey) -> Option<String> {
        self.get(key).map(|entry| entry.media_file.clone())
    }

    /// Filters out any [`PrewarmTaskSpec`] whose key is already cached in this registry.
    #[must_use]
    pub(crate) fn filter_uncached(&self, tasks: Vec<PrewarmTaskSpec>) -> Vec<PrewarmTaskSpec> {
        tasks
            .into_iter()
            .filter(|task| !self.contains(&task.key))
            .collect()
    }

    /// Loads `<players_dir>/prewarm/pov-cache.json`. Returns an empty registry if the file does
    /// not yet exist.
    pub(crate) fn load_from_dir(players_dir: &Path) -> std::io::Result<Self> {
        let path = prewarm_cache_path(players_dir);
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(error),
        };
        let persisted: PersistedPrewarmCache = serde_json::from_slice(&bytes)
            .map_err(|error| std::io::Error::new(ErrorKind::InvalidData, error))?;
        let mut registry = Self::new();
        for entry in persisted.entries {
            if !entry.key.location_id.trim().is_empty()
                && !entry.key.pov_id.trim().is_empty()
                && !entry.media_file.trim().is_empty()
            {
                registry.record(entry);
            }
        }
        Ok(registry)
    }

    /// Persists `<players_dir>/prewarm/pov-cache.json` atomically via
    /// [`crate::atomic_file::write_atomically`].
    pub(crate) fn save_to_dir(&self, players_dir: &Path) -> std::io::Result<()> {
        let persisted = PersistedPrewarmCache {
            schema_version: PREWARM_CACHE_SCHEMA_VERSION,
            entries: self.entries.values().cloned().collect(),
        };
        let bytes = serde_json::to_vec_pretty(&persisted)
            .map_err(|error| std::io::Error::new(ErrorKind::InvalidData, error))?;
        crate::atomic_file::write_atomically(
            &prewarm_directory(players_dir),
            PREWARM_CACHE_FILE,
            &bytes,
        )
    }
}

/// Scheduling priority tier for speculative POV background-plate pre-warming.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum PrewarmPriority {
    /// Current room's POVs for the active lighting band (highest priority).
    CurrentLocation,
    /// 1-hop adjacent exits' POVs for the active lighting band.
    AdjacentLocation,
    /// Upcoming `DayPeriod` lookahead POVs for an `OutdoorWindowed` current room.
    CurrentLocationLookahead,
}

/// Pure, unit-testable work item describing one POV background plate to pre-render.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PrewarmTaskSpec {
    pub(crate) key: PrewarmPlateKey,
    pub(crate) location_name: String,
    pub(crate) style_anchor: String,
    pub(crate) lighting_mode: LocationLightingMode,
    pub(crate) pov: LocationPov,
    /// Zero-based index of this POV within its [`LocationPlan`] (`0` is POV 1).
    pub(crate) pov_index: usize,
    /// Normalized `pov_id` of POV 1 for this location (`None` for POV 1 itself; `Some(pov1_id)`
    /// for POV `2..N` so they attach POV 1's rendered PNG as visual reference).
    pub(crate) anchor_pov_id: Option<String>,
    pub(crate) priority: PrewarmPriority,
}

impl PrewarmTaskSpec {
    /// Returns `true` when this task is the room's POV 1 anchor angle.
    #[must_use]
    pub(crate) const fn is_anchor(&self) -> bool {
        self.anchor_pov_id.is_none()
    }
}

/// Pure planner building the ordered, deduplicated batch of POV pre-render tasks for
/// `current_location_id` and its 1-hop adjacent locations at `clock`.
#[must_use]
pub(crate) fn build_prewarm_batch(
    spine: &StorySpineState,
    current_location_id: &str,
    clock: WorldTimestamp,
) -> Vec<PrewarmTaskSpec> {
    build_prewarm_batch_for_registry(spine, current_location_id, clock, None)
}

/// Pure planner building the ordered, deduplicated batch of POV pre-render tasks, skipping any
/// `(location_id, pov_id, lighting_band)` already cached in `registry`.
#[must_use]
pub(crate) fn build_prewarm_batch_for_registry(
    spine: &StorySpineState,
    current_location_id: &str,
    clock: WorldTimestamp,
    registry: Option<&PrewarmRegistry>,
) -> Vec<PrewarmTaskSpec> {
    let current_key = normalize_key_segment(current_location_id);
    if current_key.is_empty() {
        return Vec::new();
    }

    let plan = spine.prewarm_plan(&current_key, clock);
    let current_plan = spine.location_plan(&current_key);
    let mut tasks = Vec::new();
    let mut seen = BTreeSet::new();

    if let Some(current) = current_plan {
        let band = lighting_band_for_location(current.lighting_mode, clock);
        push_location_tasks(
            current,
            band,
            PrewarmPriority::CurrentLocation,
            registry,
            &mut seen,
            &mut tasks,
        );
    }

    for adjacent in &plan.adjacent_locations {
        let band = lighting_band_for_location(adjacent.lighting_mode, clock);
        push_location_tasks(
            adjacent,
            band,
            PrewarmPriority::AdjacentLocation,
            registry,
            &mut seen,
            &mut tasks,
        );
    }

    if let Some(current) = current_plan
        && current.lighting_mode == LocationLightingMode::OutdoorWindowed
    {
        for extra_band in lookahead_lighting_bands(current.lighting_mode, clock)
            .into_iter()
            .skip(1)
        {
            push_location_tasks(
                current,
                &extra_band,
                PrewarmPriority::CurrentLocationLookahead,
                registry,
                &mut seen,
                &mut tasks,
            );
        }
    }

    tasks
}

fn push_location_tasks(
    plan: &LocationPlan,
    lighting_band: &str,
    priority: PrewarmPriority,
    registry: Option<&PrewarmRegistry>,
    seen: &mut BTreeSet<PrewarmPlateKey>,
    out: &mut Vec<PrewarmTaskSpec>,
) {
    let location_key = normalize_key_segment(&plan.location_id);
    if location_key.is_empty() {
        return;
    }

    let anchor_pov_id = plan
        .povs
        .iter()
        .map(|pov| normalize_key_segment(&pov.pov_id))
        .find(|pov_id| !pov_id.is_empty());

    let mut effective_index = 0_usize;
    for pov in &plan.povs {
        let pov_key = normalize_key_segment(&pov.pov_id);
        if pov_key.is_empty() {
            continue;
        }
        let is_first = effective_index == 0;
        let current_index = effective_index;
        effective_index += 1;

        let key = PrewarmPlateKey::with_band(&location_key, &pov_key, lighting_band);
        if !seen.insert(key.clone()) {
            continue;
        }
        if registry.is_some_and(|cached| cached.contains(&key)) {
            continue;
        }
        let anchor = if is_first {
            None
        } else {
            anchor_pov_id
                .as_ref()
                .filter(|anchor_id| anchor_id.as_str() != pov_key.as_str())
                .cloned()
        };
        out.push(PrewarmTaskSpec {
            key,
            location_name: if plan.name.trim().is_empty() {
                plan.location_id.clone()
            } else {
                plan.name.clone()
            },
            style_anchor: plan.style_anchor.clone(),
            lighting_mode: plan.lighting_mode,
            pov: pov.clone(),
            pov_index: current_index,
            anchor_pov_id: anchor,
            priority,
        });
    }
}

/// Pure helper returning which in-flight speculative location IDs are outside
/// `{current_location_id} ∪ plan.adjacent_locations` and must be cancelled immediately.
#[must_use]
pub(crate) fn stale_speculative_locations<'a>(
    in_flight_locations: impl IntoIterator<Item = &'a str>,
    current_location_id: &str,
    plan: &PrewarmPlan,
) -> Vec<String> {
    let mut keep = BTreeSet::new();
    let current_key = normalize_key_segment(current_location_id);
    if !current_key.is_empty() {
        keep.insert(current_key);
    }
    for adjacent in &plan.adjacent_locations {
        let adj_key = normalize_key_segment(&adjacent.location_id);
        if !adj_key.is_empty() {
            keep.insert(adj_key);
        }
    }

    let mut stale = BTreeSet::new();
    for loc in in_flight_locations {
        let loc_key = normalize_key_segment(loc);
        if !loc_key.is_empty() && !keep.contains(&loc_key) {
            stale.insert(loc_key);
        }
    }
    stale.into_iter().collect()
}

/// Active `ImageGenerator` job tracked for immediate cancellation when a speculative location is
/// evicted or `cancel_all` is invoked.
struct InFlightPrewarmJob {
    job_id: u64,
    generator: Weak<ImageGenerator>,
}

impl InFlightPrewarmJob {
    fn cancel(self) {
        if let Some(generator) = self.generator.upgrade() {
            generator.cancel(self.job_id);
        }
    }
}

impl fmt::Debug for InFlightPrewarmJob {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("InFlightPrewarmJob")
            .field("job_id", &self.job_id)
            .finish()
    }
}

/// RAII guard cancelling an in-flight `ImageGenerator` job if its Tokio task is aborted before the
/// job completes.
struct PrewarmJobCancelGuard {
    job_id: u64,
    generator: Weak<ImageGenerator>,
    armed: bool,
}

impl PrewarmJobCancelGuard {
    fn new(job_id: u64, generator: Weak<ImageGenerator>) -> Self {
        Self {
            job_id,
            generator,
            armed: true,
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for PrewarmJobCancelGuard {
    fn drop(&mut self) {
        if self.armed
            && let Some(generator) = self.generator.upgrade()
        {
            generator.cancel(self.job_id);
        }
    }
}

/// Bounded speculative 1-hop multi-POV background-plate pre-render scheduler.
pub(crate) struct LocationPrewarmScheduler {
    in_flight: Mutex<BTreeMap<String, JoinHandle<()>>>,
    active_jobs: Mutex<BTreeMap<String, InFlightPrewarmJob>>,
    active_focus: Mutex<Option<String>>,
    registry: Mutex<PrewarmRegistry>,
    concurrency: Arc<Semaphore>,
}

impl fmt::Debug for LocationPrewarmScheduler {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LocationPrewarmScheduler")
            .field("active_focus", &self.active_focus())
            .field("in_flight_locations", &self.in_flight_locations())
            .field("cached_plates", &self.registry_len())
            .finish()
    }
}

impl Default for LocationPrewarmScheduler {
    fn default() -> Self {
        Self {
            in_flight: Mutex::new(BTreeMap::new()),
            active_jobs: Mutex::new(BTreeMap::new()),
            active_focus: Mutex::new(None),
            registry: Mutex::new(PrewarmRegistry::default()),
            concurrency: Arc::new(Semaphore::new(MAXIMUM_CONCURRENT_PREWARM_JOBS)),
        }
    }
}

impl LocationPrewarmScheduler {
    /// Creates a new scheduler with an empty in-memory [`PrewarmRegistry`].
    #[must_use]
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Creates a new scheduler pre-seeded with `registry`.
    #[must_use]
    pub(crate) fn with_registry(registry: PrewarmRegistry) -> Arc<Self> {
        Arc::new(Self {
            registry: Mutex::new(registry),
            ..Self::default()
        })
    }

    /// Loads `<players_dir>/prewarm/pov-cache.json` (falling back to an empty registry if absent or
    /// unreadable) and returns a ready scheduler.
    #[must_use]
    pub(crate) fn load_or_new(players_dir: &Path) -> Arc<Self> {
        let registry = PrewarmRegistry::load_from_dir(players_dir).unwrap_or_default();
        Self::with_registry(registry)
    }

    /// Returns the currently focused `location_id`, if any.
    #[must_use]
    pub(crate) fn active_focus(&self) -> Option<String> {
        self.active_focus
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Returns the sorted list of location IDs with currently running pre-warm tasks.
    #[must_use]
    pub(crate) fn in_flight_locations(&self) -> Vec<String> {
        let mut guard = self
            .in_flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        guard.retain(|_, handle| !handle.is_finished());
        guard.keys().cloned().collect()
    }

    /// Returns the number of cached POV plates tracked in the scheduler's registry.
    #[must_use]
    pub(crate) fn registry_len(&self) -> usize {
        self.registry
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }

    /// Clones a snapshot of the scheduler's [`PrewarmRegistry`].
    #[must_use]
    pub(crate) fn registry_snapshot(&self) -> PrewarmRegistry {
        self.registry
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Pure lookup returning a cached POV plate media path if already pre-rendered.
    #[must_use]
    pub(crate) fn lookup_cached_pov(
        &self,
        location_id: &str,
        pov_id: &str,
        lighting_mode: LocationLightingMode,
        clock: WorldTimestamp,
    ) -> Option<String> {
        self.registry
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .lookup_cached_pov(location_id, pov_id, lighting_mode, clock)
    }

    /// Aborts every in-flight speculative pre-warm task and cancels any active `ImageGenerator`
    /// jobs immediately.
    pub(crate) fn cancel_all(&self) {
        let handles = std::mem::take(
            &mut *self
                .in_flight
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        for (_, handle) in handles {
            handle.abort();
        }
        let jobs = std::mem::take(
            &mut *self
                .active_jobs
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        for (_, job) in jobs {
            job.cancel();
        }
        *self
            .active_focus
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
    }

    /// Schedules bounded speculative 1-hop POV pre-rendering for `current_location_id` at `clock`:
    /// - Cancels any in-flight speculative job for locations outside `{current_location_id} ∪
    ///   plan.adjacent_locations`.
    /// - Prioritizes `current_location_id` POVs before 1-hop adjacent locations.
    /// - Renders POV 1 first and passes POV 1's rendered PNG as visual reference for POV `2..N`.
    /// - Skips any `(location_id, pov_id, lighting_band)` already cached in [`PrewarmRegistry`].
    /// - Respects `DF_LOCATION_PREWARM` and [`SceneVisualStrategy::Composition`].
    pub(crate) fn schedule_for_location(
        self: &Arc<Self>,
        app: &Arc<AppState>,
        spine: &StorySpineState,
        current_location_id: &str,
        clock: WorldTimestamp,
    ) {
        let strategy = crate::narrative::scene_plate::scene_visual_strategy_for_state(app);
        let prewarm_enabled = strategy.is_composition()
            && app
                .toggles()
                .is_enabled("visuals.location_prewarm", location_prewarm_enabled());
        if !prewarm_enabled {
            self.cancel_all();
            app.record_line("NARRATIVE prewarm_skipped reason=disabled".to_owned());
            return;
        }

        let current_key = normalize_key_segment(current_location_id);
        if current_key.is_empty() {
            return;
        }

        *self
            .active_focus
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(current_key.clone());

        let plan = spine.prewarm_plan(&current_key, clock);

        // Cancel speculative jobs outside the active 1-hop horizon before spawning new ones.
        let stale_locations = {
            let mut in_flight = self
                .in_flight
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            in_flight.retain(|_, handle| !handle.is_finished());
            stale_speculative_locations(in_flight.keys().map(String::as_str), &current_key, &plan)
        };
        for stale_loc in stale_locations {
            self.cancel_location(&stale_loc);
            app.record_line(format!(
                "NARRATIVE prewarm_cancelled location={stale_loc} focus={current_key}"
            ));
        }

        let registry_snapshot = self.registry_snapshot();
        let batch =
            build_prewarm_batch_for_registry(spine, &current_key, clock, Some(&registry_snapshot));
        if batch.is_empty() {
            return;
        }

        // Group tasks by location_id while preserving priority order (current location first,
        // then 1-hop adjacent locations).
        let mut ordered_locations: Vec<String> = Vec::new();
        let mut by_location: BTreeMap<String, Vec<PrewarmTaskSpec>> = BTreeMap::new();
        for task in batch {
            let loc = task.key.location_id.clone();
            if !by_location.contains_key(&loc) {
                ordered_locations.push(loc.clone());
            }
            by_location.entry(loc).or_default().push(task);
        }

        let base_weather = spine.world_clock.weather.clone();
        let mut in_flight = self
            .in_flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        in_flight.retain(|_, handle| !handle.is_finished());

        for loc_id in ordered_locations {
            if in_flight.contains_key(&loc_id) {
                continue;
            }
            let Some(loc_tasks) = by_location.remove(&loc_id) else {
                continue;
            };
            if loc_tasks.is_empty() {
                continue;
            }
            let scheduler = Arc::clone(self);
            let task_app = Arc::clone(app);
            let task_loc = loc_id.clone();
            let weather = base_weather.clone();
            let handle = tokio::spawn(async move {
                run_location_prewarm_tasks(
                    scheduler, task_app, task_loc, loc_tasks, clock, weather,
                )
                .await;
            });
            in_flight.insert(loc_id, handle);
        }
    }

    fn cancel_location(&self, location_id: &str) {
        if let Some(handle) = self
            .in_flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(location_id)
        {
            handle.abort();
        }
        if let Some(job) = self
            .active_jobs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(location_id)
        {
            job.cancel();
        }
    }

    fn record_active_job(&self, location_id: &str, job_id: u64, generator: Weak<ImageGenerator>) {
        let earlier = self
            .active_jobs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(
                location_id.to_owned(),
                InFlightPrewarmJob { job_id, generator },
            );
        if let Some(earlier) = earlier {
            earlier.cancel();
        }
    }

    fn clear_active_job(&self, location_id: &str, job_id: u64) {
        let mut guard = self
            .active_jobs
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if guard
            .get(location_id)
            .is_some_and(|job| job.job_id == job_id)
        {
            guard.remove(location_id);
        }
    }

    fn finish_location_task(&self, location_id: &str) {
        let mut guard = self
            .in_flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if guard.get(location_id).is_some_and(JoinHandle::is_finished) {
            guard.remove(location_id);
        }
    }
}

async fn run_location_prewarm_tasks(
    scheduler: Arc<LocationPrewarmScheduler>,
    app: Arc<AppState>,
    location_id: String,
    tasks: Vec<PrewarmTaskSpec>,
    clock: WorldTimestamp,
    weather: String,
) {
    let generator = app.image_generator();
    let players_dir = app.seats().directory().to_path_buf();
    let media_dir = media_directory(app.playground().files()).to_path_buf();

    for task in tasks {
        // Re-check cache before acquiring a concurrency permit.
        if scheduler
            .registry
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&task.key)
        {
            continue;
        }

        let Ok(_permit) = scheduler.concurrency.acquire().await else {
            break;
        };

        // Re-check cache after waiting on the semaphore.
        if scheduler
            .registry
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&task.key)
        {
            continue;
        }

        let anchor_media_file = task.anchor_pov_id.as_deref().and_then(|anchor_pov| {
            let anchor_key = PrewarmPlateKey::with_band(
                &task.key.location_id,
                anchor_pov,
                &task.key.lighting_band,
            );
            scheduler
                .registry
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .lookup_by_key(&anchor_key)
        });

        let prompt =
            build_prewarm_plate_prompt(&task, clock, &weather, anchor_media_file.is_some());
        let stem = prewarm_plate_stem(&task.key);
        let avoid = prewarm_avoid_terms();
        let attached_refs: Vec<String> = anchor_media_file.iter().cloned().collect();
        let sheet_pick = (!attached_refs.is_empty()).then_some(SheetPick::Whole);

        let built = ImageRequest::new(
            &prompt,
            &stem,
            Some(Purpose::Plate),
            Some(native_plate_aspect()),
        )
        .and_then(|request| request.following(&attached_refs))
        .map(|request| request.showing_sheets(sheet_pick).avoiding(&avoid));

        let request = match built {
            Ok(request) => request,
            Err(error) => {
                app.record_line(format!(
                    "NARRATIVE prewarm_failed location={} pov={} band={} reason={}",
                    task.key.location_id,
                    task.key.pov_id,
                    task.key.lighting_band,
                    error.key()
                ));
                break;
            }
        };

        let started = match generator.start(&app, request).await {
            Ok(started) => started,
            Err(error) => {
                app.record_line(format!(
                    "NARRATIVE prewarm_failed location={} pov={} band={} reason={}",
                    task.key.location_id,
                    task.key.pov_id,
                    task.key.lighting_band,
                    error.key()
                ));
                break;
            }
        };
        let job_id = started.view.job;
        scheduler.record_active_job(&location_id, job_id, Arc::downgrade(&generator));
        let mut cancel_guard = PrewarmJobCancelGuard::new(job_id, Arc::downgrade(&generator));

        let outcome = tokio::time::timeout(SCENE_PLATE_TIMEOUT, started.finished).await;
        cancel_guard.disarm();
        scheduler.clear_active_job(&location_id, job_id);

        match outcome {
            Ok(Ok(Ok(JobView {
                state: JobState::Stored { provenance, .. },
                ..
            }))) => {
                let prewarm_file = prewarm_plate_filename(&task.key);
                let source_path = media_dir.join(&provenance.media_file);
                if let Ok(bytes) = tokio::fs::read(&source_path).await {
                    let target_dir = prewarm_directory(&players_dir);
                    let target_name = prewarm_file.clone();
                    let _ = tokio::task::spawn_blocking(move || {
                        crate::atomic_file::write_atomically(&target_dir, &target_name, &bytes)
                    })
                    .await;
                }

                let entry = PrewarmPlateEntry {
                    key: task.key.clone(),
                    media_file: provenance.media_file.clone(),
                    prewarm_file,
                    anchor_media_file: anchor_media_file.clone(),
                };
                let persist_snapshot = {
                    let mut guard = scheduler
                        .registry
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    guard.record(entry);
                    guard.clone()
                };
                let save_dir = players_dir.clone();
                let _ =
                    tokio::task::spawn_blocking(move || persist_snapshot.save_to_dir(&save_dir))
                        .await;

                app.record_line(format!(
                    "NARRATIVE prewarm_ready location={} pov={} band={} media={} anchored={}",
                    task.key.location_id,
                    task.key.pov_id,
                    task.key.lighting_band,
                    provenance.media_file,
                    anchor_media_file.is_some()
                ));
            }
            Ok(Ok(Ok(JobView {
                state: JobState::Failed { error, .. },
                ..
            }))) => {
                app.record_line(format!(
                    "NARRATIVE prewarm_failed location={} pov={} band={} reason={}",
                    task.key.location_id,
                    task.key.pov_id,
                    task.key.lighting_band,
                    error.key()
                ));
                break;
            }
            Ok(Ok(Err(error))) => {
                app.record_line(format!(
                    "NARRATIVE prewarm_failed location={} pov={} band={} reason={}",
                    task.key.location_id,
                    task.key.pov_id,
                    task.key.lighting_band,
                    error.key()
                ));
                break;
            }
            Ok(Ok(Ok(JobView {
                state: JobState::Running,
                ..
            })))
            | Ok(Err(_)) => {
                app.record_line(format!(
                    "NARRATIVE prewarm_failed location={} pov={} band={} reason=stopped",
                    task.key.location_id, task.key.pov_id, task.key.lighting_band
                ));
                break;
            }
            Err(_) => {
                generator.cancel(job_id);
                app.record_line(format!(
                    "NARRATIVE prewarm_failed location={} pov={} band={} reason=timeout",
                    task.key.location_id, task.key.pov_id, task.key.lighting_band
                ));
                break;
            }
        }
    }

    scheduler.finish_location_task(&location_id);
}

/// Builds the empty-environment prompt for one [`PrewarmTaskSpec`] using
/// [`build_composition_background_prompt`].
#[must_use]
pub(crate) fn build_prewarm_plate_prompt(
    task: &PrewarmTaskSpec,
    clock: WorldTimestamp,
    weather: &str,
    has_anchor_reference: bool,
) -> String {
    let camera_shot =
        CameraShot::from_key(&task.pov.framing_hint).unwrap_or(if task.pov_index == 0 {
            CameraShot::EstablishingWide
        } else {
            CameraShot::MediumEnsemble
        });

    let atmosphere = build_pov_atmosphere(&task.pov);
    let outdoor_clock = match task.lighting_mode {
        LocationLightingMode::IndoorFixed => None,
        LocationLightingMode::OutdoorWindowed => {
            let period = day_period_from_key(&task.key.lighting_band)
                .unwrap_or_else(|| DayPeriod::from_hour(clock.hour));
            let hour = if period == DayPeriod::from_hour(clock.hour) {
                clock.hour % 24
            } else {
                representative_hour_for_period(period)
            };
            let minute = if period == DayPeriod::from_hour(clock.hour) {
                clock.minute % 60
            } else {
                0
            };
            Some(WorldClock {
                day: clock.day.max(1),
                hour,
                minute,
                period,
                weather: weather.trim().to_owned(),
            })
        }
    };

    let base_prompt = build_composition_background_prompt(BackgroundPlatePromptInput {
        location: &task.location_name,
        atmosphere: &atmosphere,
        blueprint: None,
        room_state: None,
        camera_shot,
        world_clock: outdoor_clock.as_ref(),
        pov_id: Some(&task.pov.pov_id),
        style_anchor: (!task.style_anchor.trim().is_empty()).then_some(task.style_anchor.as_str()),
    });

    if !has_anchor_reference {
        return base_prompt;
    }

    let combined = format!("{base_prompt} {POV_ANCHOR_CONTINUITY_DIRECTION}");
    let limit = maximum_prompt_chars(Purpose::Plate);
    if combined.chars().count() <= limit {
        combined
    } else {
        let room = limit.saturating_sub(POV_ANCHOR_CONTINUITY_DIRECTION.chars().count() + 1);
        format!(
            "{} {POV_ANCHOR_CONTINUITY_DIRECTION}",
            truncate_at_word_boundary(&base_prompt, room)
        )
    }
}

fn build_pov_atmosphere(pov: &LocationPov) -> String {
    let mut parts = Vec::new();
    let label = pov.label.trim();
    if !label.is_empty() {
        parts.push(label.to_owned());
    }
    let camera = pov.camera_prompt.trim();
    if !camera.is_empty() {
        parts.push(camera.to_owned());
    }
    let framing = pov.framing_hint.trim();
    if !framing.is_empty() && CameraShot::from_key(framing).is_none() {
        parts.push(framing.to_owned());
    }
    parts.join(". ")
}

fn prewarm_avoid_terms() -> Vec<String> {
    let mut avoid = BriefStyle::default().avoid;
    for term in PREWARM_EMPTY_ENVIRONMENT_AVOID_TERMS {
        if !avoid.iter().any(|existing| existing == term) {
            avoid.push((*term).to_owned());
        }
    }
    avoid
}
